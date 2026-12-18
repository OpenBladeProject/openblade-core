//! Managed `WindowsThxBaseAudioAdmission` and the dispatcher's base-audio
//! diagnostic: the observational proof an explicit discovery carries in
//! `baseAudio`, which says whether the exact model's base audio driver graph
//! is the reviewed one (`ready`), could be provisioned (`canInstall`), or
//! neither, and why.
//!
//! The proof authorizes nothing: no operation here installs, binds or
//! changes a driver or an audio setting, and THX admission ignores it. The
//! Windows reads, the bound-package trust and the servicing-catalog trust are
//! behind [`Host`]; the evaluation, the inventory digest and the sanitizer are
//! pure and replay the managed-recorded `thx-base-audio-vectors.json`.
//!
//! Managed exceptions are kept by type and HResult ([`Failure`]) because the
//! explanation names them. A failure managed's filters do not catch escapes
//! the evaluation and the capture, as it does in managed, and becomes the
//! dispatcher's "query failed" explanation.
//!
//! Deliberate differences from managed (also in
//! `docs/windows-native-agent-thx-audio.md`):
//! - A 1024-unit cut inside a surrogate pair drops the whole pair; managed
//!   keeps the lone high surrogate.
//! - Nodes and members are ordered by folded case, managed by upper case;
//!   both agree for the ASCII names in use.
//! - The bound-package catalog check pins no publisher, as managed's; the
//!   shared native check with publishers is unchanged for other callers.
mod json;
mod recipe;
mod sanitize;
#[cfg(test)]
mod tests;
mod word_class;

use super::admission::{Profile, eq_ci, matches_codec, matches_usb};
use crate::driver_trust::paths::file_name;
use openblade_domain::ordinal_case::{
    fold_ordinal_case, starts_with_ordinal_ignoring_case, strip_prefix_ordinal_ignoring_case,
};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

#[cfg_attr(test, allow(unused_imports))]
pub(super) use recipe::{File as RecipeFile, Recipe, for_model};
pub(super) use sanitize::{MAXIMUM_DETAIL, Proof, diagnostic_proof, failed_proof};

const INTEL_ROOT: &str = r"PCI\VEN_8086&DEV_E328&SUBSYS_30101A58";
const INTEL_OED: &str = r"INTELAUDIO\DSP_CTLR_DEV_E328&VEN_8086&DEV_0222&SUBSYS_30101A58";
const INTEL_SDW: &str = r"INTELAUDIO\SDW_CTLR_DEV_E328&VEN_8086&DEV_0333&SUBSYS_30101A58";
/// Managed `MaximumDevices`: the inventory's enumeration bound.
pub(super) const MAXIMUM_DEVICES: usize = 8192;
const AUDIO_PREFIXES: [&str; 4] = [r"PCI\", r"HDAUDIO\", r"INTELAUDIO\", r"SOUNDWIRE\"];

/// The models with a reviewed base-audio recipe (managed
/// `CaptureBaseAudioForDiagnostics`).
const BASE_AUDIO_MODELS: [&str; 3] = ["RZ09-0528", "RZ09-0530", "RZ09-0581"];

/// Managed `ThxBaseAudioNode`: one present devnode's identity, ancestry,
/// status and bound driver. The field order is the serialized order the
/// inventory digest hashes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Node {
    pub(super) id: String,
    pub(super) parent: String,
    pub(super) hardware_ids: Vec<String>,
    pub(super) compatible_ids: Vec<String>,
    pub(super) status: u32,
    pub(super) problem: u32,
    pub(super) published_inf: String,
    pub(super) store_inf: String,
    pub(super) section: String,
    pub(super) provider: String,
    pub(super) version: String,
    pub(super) service: String,
    pub(super) class: String,
}

/// Managed `ThxBaseAudioAdmissionSnapshot`. `target` is the root's private
/// instance identity, which the sanitizer removes from `identity`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Snapshot {
    pub(super) exact_root: bool,
    pub(super) ready: bool,
    pub(super) can_install: bool,
    pub(super) target: String,
    pub(super) identity: String,
}

/// A managed exception: its type name, its `HResult` and its message, which
/// an explanation carries only for `InvalidDataException`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Failure {
    pub(super) type_name: &'static str,
    pub(super) hresult: u32,
    pub(super) message: String,
}

/// Each exception type's default `HResult`, as the managed recorder's
/// `exceptions` section pins it.
const DEFAULT_HRESULTS: [(&str, u32); 14] = [
    ("InvalidDataException", 0x8013_1501),
    ("IOException", 0x8013_1620),
    ("FileNotFoundException", 0x8007_0002),
    ("DirectoryNotFoundException", 0x8007_0003),
    ("PathTooLongException", 0x8007_00CE),
    ("UnauthorizedAccessException", 0x8007_0005),
    ("CryptographicException", 0x8013_1501),
    ("Win32Exception", 0x8000_4005),
    ("InvalidOperationException", 0x8013_1509),
    ("ArgumentException", 0x8007_0057),
    ("ArgumentOutOfRangeException", 0x8013_1502),
    ("ArgumentNullException", 0x8000_4003),
    ("DecoderFallbackException", 0x8007_0057),
    ("OperationCanceledException", 0x8013_153B),
];

/// The exception types managed's `catch ... when` filters accept: the
/// `IOException`, `InvalidDataException`, `UnauthorizedAccessException`,
/// `CryptographicException`, `Win32Exception`, `InvalidOperationException`
/// and `ArgumentException` families this port can raise.
const CAUGHT: [&str; 13] = [
    "IOException",
    "FileNotFoundException",
    "DirectoryNotFoundException",
    "PathTooLongException",
    "InvalidDataException",
    "UnauthorizedAccessException",
    "CryptographicException",
    "Win32Exception",
    "InvalidOperationException",
    "ArgumentException",
    "ArgumentOutOfRangeException",
    "ArgumentNullException",
    "DecoderFallbackException",
];

impl Failure {
    /// An exception of `type_name` with its default `HResult`.
    pub(super) fn new(type_name: &'static str, message: impl Into<String>) -> Self {
        let hresult = DEFAULT_HRESULTS
            .iter()
            .find(|(name, _)| *name == type_name)
            .map_or(0x8013_1500, |(_, hresult)| *hresult);
        Self {
            type_name,
            hresult,
            message: message.into(),
        }
    }

    pub(super) fn invalid_data(message: impl Into<String>) -> Self {
        Self::new("InvalidDataException", message)
    }

    pub(super) fn cryptographic(message: impl Into<String>) -> Self {
        Self::new("CryptographicException", message)
    }

    /// `new Win32Exception(code)`, whose `HResult` is always `E_FAIL`.
    pub(super) fn win32(code: u32) -> Self {
        Self::new("Win32Exception", format!("Win32 error {code}"))
    }

    /// .NET's `Win32Marshal.GetExceptionForWin32Error`: the exception a
    /// file or directory operation raises for a Windows error.
    pub(super) fn file_error(code: u32) -> Self {
        let message = format!("Win32 error {code}");
        match code {
            2 => Self::new("FileNotFoundException", message),
            3 => Self::new("DirectoryNotFoundException", message),
            5 => Self::new("UnauthorizedAccessException", message),
            206 => Self::new("PathTooLongException", message),
            995 => Self::new("OperationCanceledException", message),
            code => Self {
                type_name: "IOException",
                hresult: 0x8007_0000 | (code & 0xFFFF),
                message,
            },
        }
    }

    /// Whether managed's admission filters catch it.
    fn caught(&self) -> bool {
        CAUGHT.contains(&self.type_name)
    }

    /// The `({Type}, 0x{HResult:X8})` an explanation names.
    fn describe(&self) -> String {
        format!("({}, 0x{:08X})", self.type_name, self.hresult)
    }
}

/// The Windows reads and trust checks of one capture. The production host
/// is `admission::windows::base_audio`; tests script it.
pub(super) trait Host {
    /// Managed `GetExactHostProfile`.
    fn exact_host_profile(&self) -> Result<Option<&'static Profile>, Failure>;
    /// Managed `ReadInventory`, which resolves the model's recipe after it
    /// opens the device set.
    fn inventory(&self, profile: &Profile) -> Result<Vec<Node>, Failure>;
    /// Managed `VerifyPinnedPackage`.
    fn verify_pinned(&self, node: &Node, recipe: &Recipe) -> Result<String, Failure>;
    /// Managed `VerifyInbox`.
    fn verify_inbox(&self, inf: &str, sys: &str, bound_store_inf: &str) -> Result<String, Failure>;
}

/// Managed `CaptureBaseAudioForDiagnostics`: only the models with a
/// reviewed recipe are evaluated.
pub(super) fn capture_for_diagnostics(host: &impl Host) -> Result<Option<Snapshot>, Failure> {
    match host.exact_host_profile()? {
        Some(profile) if BASE_AUDIO_MODELS.contains(&profile.model_number) => {
            capture(profile, host).map(Some)
        }
        _ => Ok(None),
    }
}

/// Managed `Capture`: the exact host again, the inventory and the
/// evaluation.
pub(super) fn capture(profile: &Profile, host: &impl Host) -> Result<Snapshot, Failure> {
    let unreadable = |failure: Failure| {
        if failure.caught() {
            Ok(Snapshot {
                exact_root: false,
                ready: false,
                can_install: false,
                target: String::new(),
                identity: format!(
                    "Base-audio inventory was not readable {}.",
                    failure.describe()
                ),
            })
        } else {
            Err(failure)
        }
    };
    match host.exact_host_profile() {
        Ok(Some(host_profile)) if eq_ci(host_profile.model_number, profile.model_number) => {}
        Ok(_) => {
            return Ok(Snapshot {
                exact_root: false,
                ready: false,
                can_install: false,
                target: String::new(),
                identity: "Exact host identity was not confirmed.".into(),
            });
        }
        Err(failure) => return unreadable(failure),
    }
    let nodes = match host.inventory(profile) {
        Ok(nodes) => nodes,
        Err(failure) => return unreadable(failure),
    };
    evaluate(
        profile,
        &nodes,
        |node, recipe| host.verify_pinned(node, recipe),
        |inf, sys, bound| host.verify_inbox(inf, sys, bound),
    )
}

/// Managed `Evaluate`: the admission of one inventory, with each pinned or
/// inbox trust check supplied.
pub(super) fn evaluate(
    profile: &Profile,
    nodes: &[Node],
    verify_pinned: impl FnMut(&Node, &Recipe) -> Result<String, Failure>,
    verify_inbox: impl FnMut(&str, &str, &str) -> Result<String, Failure>,
) -> Result<Snapshot, Failure> {
    let mut evaluation = Evaluation {
        evidence: Vec::new(),
        target: String::new(),
        exact: false,
        verify_pinned,
        verify_inbox,
    };
    match evaluation.run(profile, nodes) {
        Err(failure) if failure.caught() => {
            let message = if failure.type_name == "InvalidDataException" {
                format!(" {}", failure.message)
            } else {
                String::new()
            };
            Ok(evaluation.result(
                false,
                false,
                &format!(
                    "Base-audio package or inbox trust was not confirmed {}.{message}",
                    failure.describe()
                ),
            ))
        }
        result => result,
    }
}

struct Evaluation<P, I> {
    evidence: Vec<String>,
    target: String,
    exact: bool,
    verify_pinned: P,
    verify_inbox: I,
}

/// The pinned binding one devnode must have.
struct Binding<'a> {
    inf: &'a str,
    section: &'a str,
    service: &'a str,
    provider: &'a str,
    version: &'a str,
    class: &'a str,
}

/// Managed `Path.ChangeExtension(inf, ".sys")` of a reviewed INF name.
fn sys_of(inf: &str) -> String {
    let stem = inf.rfind('.').map_or(inf, |dot| &inf[..dot]);
    format!("{stem}.sys")
}

/// `Convert.ToHexString`.
fn upper_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

fn fold(value: &str) -> String {
    value.chars().map(fold_ordinal_case).collect()
}

/// `StringComparer.OrdinalIgnoreCase.Compare` over device identities.
pub(super) fn compare_ignoring_case(left: &str, right: &str) -> std::cmp::Ordering {
    fold(left).encode_utf16().cmp(fold(right).encode_utf16())
}

fn has_hardware(node: &Node, id: &str) -> bool {
    let revision = format!("{id}&REV_");
    node.hardware_ids
        .iter()
        .any(|value| eq_ci(value, id) || starts_with_ordinal_ignoring_case(value, &revision))
}

fn healthy(node: &Node) -> bool {
    node.problem == 0
        && node.status & 0x400 == 0
        && (node.status & 8 != 0 || node.service.is_empty())
        && !node.published_inf.is_empty()
        && !node.store_inf.is_empty()
}

fn unbound(node: &Node) -> bool {
    node.problem == 28
        && node.published_inf.is_empty()
        && node.store_inf.is_empty()
        && node.service.is_empty()
        && node.section.is_empty()
        && node.provider.is_empty()
        && node.version.is_empty()
}

pub(super) fn starts_with_any(id: &str, prefixes: &[&str]) -> bool {
    prefixes
        .iter()
        .any(|prefix| starts_with_ordinal_ignoring_case(id, prefix))
}

fn is_audio(node: &Node) -> bool {
    starts_with_any(&node.id, &AUDIO_PREFIXES)
}

/// Managed `MatchesInstallRoot`.
pub(super) fn matches_install_root(node: &Node, matches: &[String]) -> bool {
    node.hardware_ids
        .iter()
        .chain(&node.compatible_ids)
        .any(|id| matches.iter().any(|candidate| eq_ci(id, candidate)))
}

/// `value.LastIndexOf(pattern, StringComparison.OrdinalIgnoreCase)`.
fn last_index_ignoring_case(value: &str, pattern: &str) -> Option<usize> {
    value
        .char_indices()
        .rev()
        .map(|(index, _)| index)
        .find(|&index| strip_prefix_ordinal_ignoring_case(&value[index..], pattern).is_some())
}

/// Managed `ObservedPeripheralPart`: the three RZ09-0581 function devnodes
/// observed under their Realtek peripheral.
fn observed_peripheral_part(function_id: &str) -> Option<&'static str> {
    [
        (
            r"SOUNDWIRE\SDCA_FUNCTION_10&MAN_025D&FUNC_0721&TYPE_06&VER_01&ADR_01&LID_03&UID_00&SUBSYS_30101A58",
            "0721",
        ),
        (
            r"SOUNDWIRE\SDCA_FUNCTION_11&MAN_025D&FUNC_0721&TYPE_0B&VER_01&ADR_04&LID_03&UID_00&SUBSYS_30101A58",
            "0721",
        ),
        (
            r"SOUNDWIRE\SDCA_FUNCTION_10&MAN_025D&FUNC_1320&TYPE_01&VER_01&ADR_04&LID_03&UID_00&SUBSYS_30101A58",
            "1320",
        ),
    ]
    .into_iter()
    .find(|(id, _)| eq_ci(function_id, id))
    .map(|(_, part)| part)
}

/// The reviewed Intel child packages by original INF name: section, service
/// and class. Managed lower-cases the name with the invariant culture,
/// which for these ASCII names is ordinal case-insensitive equality.
const INTEL_CHILDREN: [(&str, &str, &str, &str); 9] = [
    ("intcoed.inf", "IntcOED_PTL_11.NT", "IntcOED", "System"),
    ("intcsdwbus.inf", "IntcSdwBus.NT", "IntcSdwBus", "System"),
    ("intcdmic.inf", "IntcAudModel.NT", "IntcDMic", "MEDIA"),
    ("intcbtau.inf", "IntcAudModel.NT", "IntcBTAu", "MEDIA"),
    ("intcusb.inf", "IntcAudModel.NT", "IntcUSB", "MEDIA"),
    ("intcsst.inf", "IntcAudModel.NT", "IntcSST", "MEDIA"),
    ("intcsbtle.inf", "Audio_Device.NT", "IntcSBtLe", "MEDIA"),
    ("intcssdw.inf", "Audio_Device.NT", "IntcSSdw", "MEDIA"),
    // DetectionVerificationDrv.inf's E328 Win11 section; its version is
    // independent of SST.
    (
        "detectionverificationdrv.inf",
        "IntcDVWin11.NT",
        "WUDFRd",
        "System",
    ),
];

impl<P, I> Evaluation<P, I>
where
    P: FnMut(&Node, &Recipe) -> Result<String, Failure>,
    I: FnMut(&str, &str, &str) -> Result<String, Failure>,
{
    /// Managed `Result`: the reason, then every evidence entry.
    fn result(&self, ready: bool, can_install: bool, reason: &str) -> Snapshot {
        Snapshot {
            exact_root: self.exact,
            ready,
            can_install,
            target: self.target.clone(),
            identity: format!("{reason} | {}", self.evidence.join(" | ")),
        }
    }

    fn observe(&mut self, node: &Node) {
        self.evidence.push(format!(
            "{}:{}:{}:{}:problem={}",
            file_name(&node.store_inf),
            node.version,
            node.section,
            node.service,
            node.problem
        ));
    }

    /// Managed `Pinned`.
    fn pinned(&mut self, node: &Node, binding: &Binding, recipe: &Recipe) -> Result<bool, Failure> {
        self.observe(node);
        if !healthy(node)
            || !eq_ci(file_name(&node.store_inf), binding.inf)
            || !eq_ci(&node.section, binding.section)
            || !eq_ci(&node.service, binding.service)
            || !eq_ci(&node.provider, binding.provider)
            || !eq_ci(&node.version, binding.version)
            || !eq_ci(&node.class, binding.class)
        {
            return Ok(false);
        }
        self.evidence
            .push(format!("verifying={}", file_name(&node.store_inf)));
        let verified = (self.verify_pinned)(node, recipe)?;
        self.evidence.push(verified);
        Ok(true)
    }

    /// Managed `Inbox`.
    fn inbox(
        &mut self,
        node: &Node,
        inf: &str,
        section: &str,
        service: &str,
        class: &str,
        matching_id: &str,
    ) -> Result<bool, Failure> {
        self.observe(node);
        if !healthy(node)
            || !eq_ci(file_name(&node.store_inf), inf)
            || !eq_ci(&node.section, section)
            || !eq_ci(&node.service, service)
            || !eq_ci(&node.provider, "Microsoft")
            || !eq_ci(&node.class, class)
            || !node
                .hardware_ids
                .iter()
                .chain(&node.compatible_ids)
                .any(|id| eq_ci(id, matching_id))
        {
            return Ok(false);
        }
        self.verify_inbox_member(inf, &node.store_inf)?;
        Ok(true)
    }

    fn verify_inbox_member(&mut self, inf: &str, bound_store_inf: &str) -> Result<(), Failure> {
        self.evidence.push(format!("verifying={inf}"));
        let verified = (self.verify_inbox)(inf, &sys_of(inf), bound_store_inf)?;
        self.evidence.push(verified);
        Ok(())
    }

    fn run(&mut self, profile: &Profile, nodes: &[Node]) -> Result<Snapshot, Failure> {
        let mut identities = HashSet::with_capacity(nodes.len());
        if nodes.len() > MAXIMUM_DEVICES
            || !nodes.iter().all(|node| identities.insert(fold(&node.id)))
        {
            return Ok(self.result(
                false,
                false,
                "The device inventory is oversized or has duplicate identities.",
            ));
        }
        if !nodes.iter().any(|node| matches_usb(profile, &node.id)) {
            return Ok(self.result(false, false, "The exact model USB identity is absent."));
        }
        let intel = profile.model_number == "RZ09-0581";
        if !intel && !matches!(profile.model_number, "RZ09-0528" | "RZ09-0530") {
            return Ok(self.result(
                false,
                false,
                "This model has no reviewed base-audio recipe.",
            ));
        }
        let recipe = for_model(profile.model_number)?;
        let expected = if intel {
            INTEL_ROOT
        } else {
            match profile.codec_hardware_ids {
                [id] => id,
                _ => {
                    return Err(Failure::new(
                        "InvalidOperationException",
                        "Sequence contains more than one element",
                    ));
                }
            }
        };
        // PnPUtil /install considers all matches. A second or foreign
        // matching controller must not become an incidental install target.
        let roots: Vec<&Node> = nodes
            .iter()
            .filter(|node| matches_install_root(node, &recipe.root_hardware_ids))
            .collect();
        let [root] = roots[..] else {
            return Ok(self.result(
                false,
                false,
                "The install root is missing, duplicated, or belongs to another model.",
            ));
        };
        if !has_hardware(root, expected) {
            return Ok(self.result(
                false,
                false,
                "The install root is missing, duplicated, or belongs to another model.",
            ));
        }
        if root.parent.is_empty() {
            return Ok(self.result(false, false, "The root parent identity is unreadable."));
        }
        self.target.clone_from(&root.id);
        self.exact = true;
        let mut relevant: Vec<&Node> = nodes
            .iter()
            .filter(|node| is_audio(node) || eq_ci(&node.id, &root.id))
            .collect();
        relevant.sort_by(|left, right| compare_ignoring_case(&left.id, &right.id));
        // The hash records the whole private topology and binding
        // observation without putting instance identities in diagnostics.
        self.evidence.push(format!(
            "inventory={}",
            upper_hex(&Sha256::digest(json::nodes(&relevant).as_bytes()))
        ));
        if !intel {
            return self.realtek(root, recipe);
        }
        self.intel(profile, root, &relevant, recipe)
    }

    fn realtek(&mut self, root: &Node, recipe: &Recipe) -> Result<Snapshot, Failure> {
        self.observe(root);
        if unbound(root) {
            return Ok(self.result(
                false,
                true,
                "The exact Realtek codec is present without a driver (problem 28).",
            ));
        }
        if eq_ci(file_name(&root.store_inf), "hdaudio.inf") {
            let basic = self.inbox(
                root,
                "hdaudio.inf",
                "HdAudModel",
                "HdAudAddService",
                "MEDIA",
                r"HDAUDIO\FUNC_01",
            )?;
            return Ok(self.result(
                false,
                basic,
                if basic {
                    "The exact codec uses the trusted Microsoft basic audio driver."
                } else {
                    "The basic audio binding is unrecognized or unhealthy."
                },
            ));
        }
        // Both reviewed Realtek model sections use the same service,
        // provider and build.
        let ready = self.pinned(
            root,
            &Binding {
                inf: "HDXACPRazer.inf",
                section: "IntcAzAudModel.NTamd64",
                service: "IntcAzAudAddService",
                provider: "Realtek Semiconductor Corp.",
                version: "6.0.9906.1",
                class: "MEDIA",
            },
            recipe,
        )?;
        Ok(self.result(
            ready,
            false,
            if ready {
                "The bound Realtek base package is complete and trusted."
            } else {
                "The existing Realtek binding is not the reviewed package; preserve it."
            },
        ))
    }

    fn intel(
        &mut self,
        profile: &Profile,
        root: &Node,
        relevant: &[&Node],
        recipe: &Recipe,
    ) -> Result<Snapshot, Failure> {
        // Windows supplies these roles independently of the vendor CAB:
        // current servicing-catalog trust, without pinning a Windows build.
        for inf in ["sdcaclass.inf", "sdcamfd.inf", "sdcaaggregator.inf"] {
            self.verify_inbox_member(inf, "")?;
        }
        let graph: HashMap<String, &Node> = relevant
            .iter()
            .map(|node| (fold(&node.id), *node))
            .collect();
        let node = |id: &str| graph.get(&fold(id)).copied();
        let descendant = |start: &Node, ancestor: &Node| {
            // A local reference, so the walk can move to map entries.
            let mut node: &Node = start;
            let mut seen = HashSet::new();
            let mut depth = 0;
            while depth < 16 && seen.insert(fold(&node.id)) {
                if eq_ci(&node.parent, &ancestor.id) {
                    return true;
                }
                let Some(parent) = graph.get(&fold(&node.parent)) else {
                    return false;
                };
                node = *parent;
                depth += 1;
            }
            false
        };
        let oed: Vec<&Node> = relevant
            .iter()
            .copied()
            .filter(|node| has_hardware(node, INTEL_OED))
            .collect();
        let sdw: Vec<&Node> = relevant
            .iter()
            .copied()
            .filter(|node| has_hardware(node, INTEL_SDW))
            .collect();
        if oed.len() > 1
            || sdw.len() > 1
            || oed.iter().any(|node| !eq_ci(&node.parent, &root.id))
            || sdw
                .iter()
                .any(|node| oed.len() != 1 || !eq_ci(&node.parent, &oed[0].id))
        {
            return Ok(self.result(
                false,
                false,
                "The Intel controller ancestry is duplicated or inconsistent.",
            ));
        }
        if unbound(root) {
            self.observe(root);
            let children_absent = !relevant.iter().any(|node| {
                !eq_ci(&node.id, &root.id)
                    && starts_with_any(&node.id, &[r"INTELAUDIO\", r"SOUNDWIRE\"])
            });
            return Ok(self.result(
                false,
                children_absent,
                if children_absent {
                    "The exact PCI audio root is unbound (problem 28); its children are not yet enumerated."
                } else {
                    "An unbound PCI root has inconsistent audio children."
                },
            ));
        }
        let root_binding = Binding {
            inf: "IntcAudioBus.inf",
            section: "IntcAudioBusPTLplus.NT",
            service: "IntcAudioBus",
            provider: "Intel(R) Corporation",
            version: "20.43.12634.0",
            class: "System",
        };
        if !self.pinned(root, &root_binding, recipe)? {
            return Ok(self.result(
                false,
                false,
                "The existing Intel root binding is unknown, unhealthy, or changed; preserve it.",
            ));
        }
        let mut incomplete = oed.is_empty() || sdw.is_empty();
        for child in relevant
            .iter()
            .copied()
            .filter(|node| starts_with_ordinal_ignoring_case(&node.id, r"INTELAUDIO\"))
        {
            if !descendant(child, root) {
                return Ok(self.result(
                    false,
                    false,
                    "An Intel audio child has unconfirmed root ancestry.",
                ));
            }
            if unbound(child) {
                self.observe(child);
                incomplete = true;
                continue;
            }
            let original = file_name(&child.store_inf);
            let version = if eq_ci(original, "DetectionVerificationDrv.inf") {
                "1.0.4139.0"
            } else {
                "20.43.12634.0"
            };
            let reviewed = match INTEL_CHILDREN
                .iter()
                .find(|(name, ..)| eq_ci(original, name))
            {
                Some(&(_, section, service, class)) => self.pinned(
                    child,
                    &Binding {
                        inf: original,
                        section,
                        service,
                        provider: "Intel(R) Corporation",
                        version,
                        class,
                    },
                    recipe,
                )?,
                None => false,
            };
            if !reviewed {
                return Ok(self.result(
                    false,
                    false,
                    &format!(
                        "The existing Intel child {original}:{}:{}:{} is not reviewed; preserve it.",
                        child.version, child.section, child.service
                    ),
                ));
            }
        }
        // A partially recognized graph can be completed once; an unknown
        // bound child above blocks repair.
        if incomplete {
            let soundwire = relevant
                .iter()
                .any(|node| starts_with_ordinal_ignoring_case(&node.id, r"SOUNDWIRE\"));
            return Ok(self.result(
                false,
                !soundwire,
                "The recognized Intel graph is incomplete; existing SoundWire nodes require complete controller ancestry.",
            ));
        }
        let sdw = sdw[0];
        let codecs: Vec<&Node> = relevant
            .iter()
            .copied()
            .filter(|node| matches_codec(profile, node.hardware_ids.iter().map(String::as_str)))
            .collect();
        if codecs.is_empty() {
            return Ok(self.result(
                false,
                false,
                "The Intel drivers are present but the exact codec graph is missing.",
            ));
        }
        let has_id = |node: &Node, id: &str| node.hardware_ids.iter().any(|value| eq_ci(value, id));
        for &codec in &codecs {
            let Some(parent) = node(&codec.parent).filter(|_| descendant(codec, sdw)) else {
                return Ok(self.result(
                    false,
                    false,
                    "The exact codec has unconfirmed SoundWire ancestry.",
                ));
            };
            if has_id(codec, r"SDCA\AGGREGATEDSPEAKER") {
                let recognized = self.inbox(
                    codec,
                    "sdcaaggregator.inf",
                    "SdcaAggregator_ChildDevice.NT",
                    "",
                    "MEDIA",
                    r"SDCA\AGGREGATEDSPEAKER",
                )? && eq_ci(&parent.parent, &sdw.id)
                    && self.inbox(
                        parent,
                        "sdcaaggregator.inf",
                        "SdcaAggregator_Device.NT",
                        "SdcaAggregatorInbox",
                        "MEDIA",
                        r"SOUNDWIRE\SDCA_AGGREGATOR",
                    )?;
                if !recognized {
                    return Ok(self.result(
                        false,
                        false,
                        "The exact aggregated codec binding is unrecognized.",
                    ));
                }
                continue;
            }
            let codec_id = codec
                .hardware_ids
                .iter()
                .find(|id| {
                    profile
                        .codec_hardware_ids
                        .iter()
                        .any(|expected| eq_ci(id, expected))
                })
                .map_or("", String::as_str);
            let Some(end) = last_index_ignoring_case(codec_id, "&DynamicEnumSpeaker0") else {
                // `codecId[..-1]`.
                return Err(Failure::new(
                    "ArgumentOutOfRangeException",
                    "Specified argument was out of the range of valid values.",
                ));
            };
            let function_id = &codec_id[..end];
            let Some(part) = observed_peripheral_part(function_id)
                .filter(|_| parent.hardware_ids.iter().any(|id| eq_ci(id, function_id)))
            else {
                return Ok(self.result(
                    false,
                    false,
                    "The dynamic codec parent is a different audio function.",
                ));
            };
            let function = parent
                .compatible_ids
                .iter()
                .find(|id| {
                    eq_ci(id, r"SDCA_10\AUDIOFUNCTION") || eq_ci(id, r"SDCA_11\AUDIOFUNCTION")
                })
                .map_or("", String::as_str);
            let peripheral_prefix = format!(r"SOUNDWIRE\SDCA_PERIPHERAL&MAN_025D&PART_{part}&");
            let recognized = self.inbox(
                codec,
                "sdcaclass.inf",
                "SdcaClass_Device_Child.NT",
                "",
                "MEDIA",
                r"SDCA\DynamicEnumChild",
            )? && !function.is_empty()
                && self.inbox(
                    parent,
                    "sdcaclass.inf",
                    "SdcaClass_Device.NT",
                    "SdcaClassInbox",
                    "MEDIA",
                    function,
                )?
                && match node(&parent.parent) {
                    Some(peripheral) => {
                        eq_ci(&peripheral.parent, &sdw.id)
                            && peripheral.hardware_ids.iter().any(|id| {
                                starts_with_ordinal_ignoring_case(id, &peripheral_prefix)
                                    && id.split('&').any(|part| eq_ci(part, "SUBSYS_30101A58"))
                            })
                            && self.inbox(
                                peripheral,
                                "sdcamfd.inf",
                                "SdcaMfd_Device.NT",
                                "SdcaMfdInbox",
                                "System",
                                r"SOUNDWIRE\SDCA_PERIPHERAL",
                            )?
                    }
                    None => false,
                };
            if !recognized {
                return Ok(self.result(
                    false,
                    false,
                    "The exact dynamic codec binding or peripheral ancestry is unrecognized.",
                ));
            }
        }
        if !codecs
            .iter()
            .any(|node| has_id(node, r"SDCA\DynamicEnumChild"))
            || !codecs
                .iter()
                .any(|node| has_id(node, r"SDCA\AGGREGATEDSPEAKER"))
        {
            return Ok(self.result(
                false,
                false,
                "The exact dynamic and aggregated codec roles are not both present.",
            ));
        }
        Ok(self.result(
            true,
            false,
            "The bound Intel and Windows SDCA audio graph is complete and trusted.",
        ))
    }
}
