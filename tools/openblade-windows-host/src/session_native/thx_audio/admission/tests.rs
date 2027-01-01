//! Managed `Check`'s order, messages and availability over a scripted host.
//! Managed `Check` reads Windows directly and is not injectable, so its
//! matrix is ported here case by case rather than recorded.
use super::driver_api::{Node, PackageFiles};
use super::*;
use std::cell::Cell;

const CODEC: &str = r"HDAUDIO\FUNC_01&VEN_10EC&DEV_0298&SUBSYS_1A58300E";
const STORE: &str = r"C:\Windows\System32\DriverStore\FileRepository";

/// One fresh observation per call, as `Check` reads it.
struct ScriptedHost {
    interactive: Result<bool, Fault>,
    names: HostNames,
    identities: Result<bool, Fault>,
    controller: Result<bool, Fault>,
    native: NativeComponent,
    service: Result<Option<String>, Fault>,
    nodes: Vec<Node>,
    catalog_fault: Option<Fault>,
    inventory_fault: Option<Fault>,
    identity_checks: Cell<usize>,
    /// Files outside the DriverStore that exist.
    files: Vec<String>,
    legacy_apo: Result<String, Fault>,
    legacy_apo_reads: Cell<usize>,
}

fn names(product: &str) -> HostNames {
    HostNames {
        bios_manufacturer: Some("Razer".into()),
        bios_product: Some(product.into()),
        system_manufacturer: Some("Razer".into()),
        system_product: Some(product.into()),
    }
}

fn node(id: &str, parent: &str, hardware_id: &str, inf: &str) -> Node {
    Node {
        id: id.into(),
        parent: parent.into(),
        hardware_ids: vec![hardware_id.into()],
        status: 8,
        problem: 0,
        store_inf: inf.into(),
    }
}

fn service_binary() -> String {
    format!(r"{STORE}\thx_rznb11_svc.inf_amd64_1\thx_rznb11_svc.exe")
}

/// A healthy admitted RZ09-0528 with its bound rznb11 stack.
fn admitted() -> ScriptedHost {
    ScriptedHost {
        interactive: Ok(true),
        names: names("Blade 16 - RZ09-0528"),
        identities: Ok(true),
        controller: Ok(false),
        native: NativeComponent::Verified,
        service: Ok(Some(service_binary())),
        nodes: vec![
            node(
                r"HDAUDIO\CODEC",
                "",
                CODEC,
                &format!(r"{STORE}\realtek.inf_amd64_1\realtek.inf"),
            ),
            node(
                r"SWD\THX\SVC",
                r"HDAUDIO\CODEC",
                r"SWC\VEN_THX&SID_RZNB11SVC",
                &format!(r"{STORE}\thx_rznb11_svc.inf_amd64_1\thx_rznb11_svc.inf"),
            ),
            node(
                r"SWD\THX\APO",
                r"HDAUDIO\CODEC",
                r"SWC\VEN_THX&AID_RZNB11APO4",
                &format!(r"{STORE}\thx_rznb11_apo4.inf_amd64_1\thx_rznb11_apo4.inf"),
            ),
        ],
        catalog_fault: None,
        inventory_fault: None,
        identity_checks: Cell::new(0),
        files: Vec::new(),
        legacy_apo: Ok(String::new()),
        legacy_apo_reads: Cell::new(0),
    }
}

const LEGACY_SERVICE: &str = r"C:\Windows\System32\VSSrv.exe";
const LEGACY_APO: &str = r"C:\Windows\System32\THXOutAPO-AVX2-v2.6.dll";

/// A healthy admitted RZ09-0483 with its bound legacy 2.6.5 stack. Its
/// native component is missing: the legacy backend does not load it.
fn legacy() -> ScriptedHost {
    let profile = &PROFILES[4];
    assert_eq!(profile.model_number, "RZ09-0483");
    ScriptedHost {
        names: names(profile.product_name),
        native: NativeComponent::Missing,
        service: Ok(Some(LEGACY_SERVICE.into())),
        nodes: vec![
            node(
                r"INTELAUDIO\CODEC",
                "",
                profile.codec_hardware_ids[0],
                &format!(r"{STORE}\intcaudiobus.inf_amd64_1\intcaudiobus.inf"),
            ),
            node(
                r"SWD\THX\SVC",
                r"INTELAUDIO\CODEC",
                r"SWC\VEN_THX&PID_THXSVC",
                &format!(r"{STORE}\thxrtsvc.inf_amd64_1\THXRTSVC.inf"),
            ),
            node(
                r"SWD\THX\APO",
                r"INTELAUDIO\CODEC",
                r"SWC\VEN_THX&CID_THXAPO_SSE2",
                &format!(r"{STORE}\thxrtapo.inf_amd64_1\THXRTAPO.inf"),
            ),
        ],
        files: vec![LEGACY_SERVICE.into(), LEGACY_APO.into()],
        legacy_apo: Ok(LEGACY_APO.into()),
        ..admitted()
    }
}

impl PackageFiles for ScriptedHost {
    fn file_exists(&self, path: &str) -> bool {
        path.starts_with(STORE) || self.files.iter().any(|file| file == path)
    }

    fn catalogs(&self, root: &str) -> Result<Vec<String>, Fault> {
        Ok(vec![format!(r"{root}\package.cat")])
    }

    fn verify_catalog_members(&self, catalog: &str, members: &[&str]) -> Result<String, Fault> {
        if let Some(fault) = &self.catalog_fault {
            return Err(fault.clone());
        }
        Ok(format!("{catalog}|{}", members.join("|")))
    }
}

impl Host for ScriptedHost {
    fn interactive_user(&self) -> Result<bool, Fault> {
        self.interactive.clone()
    }

    fn host_names(&self) -> Result<HostNames, Fault> {
        Ok(self.names.clone())
    }

    fn device_identities(&self, profile: &Profile) -> Result<bool, Fault> {
        self.identity_checks.set(self.identity_checks.get() + 1);
        assert!(matches_host(profile, &self.names));
        self.identities.clone()
    }

    fn competing_controller(&self) -> Result<bool, Fault> {
        self.controller.clone()
    }

    fn native_component(&self) -> NativeComponent {
        self.native
    }

    fn legacy_apo_path(&self) -> Result<String, Fault> {
        self.legacy_apo_reads.set(self.legacy_apo_reads.get() + 1);
        self.legacy_apo.clone()
    }

    fn running_service_binary(&self, service: &str) -> Result<Option<String>, Fault> {
        let legacy = self.names.bios_product.as_deref().is_some_and(|product| {
            PROFILES.iter().any(|profile| {
                profile.product_name == product && profile.backend == Backend::Legacy265
            })
        });
        assert_eq!(
            service,
            if legacy {
                "VSSrv"
            } else {
                "thx_rznb11_service"
            }
        );
        self.service.clone()
    }

    fn driver_inventory(&self) -> Result<Vec<Node>, Fault> {
        match &self.inventory_fault {
            Some(fault) => Err(fault.clone()),
            None => Ok(self.nodes.clone()),
        }
    }
}

fn refused(admission: &Admission) -> (Availability, &str, Option<&str>) {
    (
        admission.availability,
        admission.error.as_deref().unwrap(),
        admission.profile.map(|profile| profile.model_number),
    )
}

#[test]
fn an_admitted_v4_stack_is_writable_with_a_stack_identity() {
    let admission = check(&admitted());
    assert!(admission.is_available());
    assert_eq!(admission.availability, Availability::Available);
    assert!(admission.mutation_allowed);
    assert!(admission.requires_endpoint_probe);
    assert_eq!(admission.profile.unwrap().model_number, "RZ09-0528");
    assert_eq!(admission.driver_stack_identity.len(), 64);
    // A V4 stack has no registered legacy APO to read.
    assert_eq!(admitted().legacy_apo_reads.get(), 0);
    // The identity is an observation: a changed package changes it.
    let mut updated = admitted();
    updated.nodes[1].store_inf = format!(r"{STORE}\thx_rznb11_svc.inf_amd64_2\thx_rznb11_svc.inf");
    updated.service = Ok(Some(format!(
        r"{STORE}\thx_rznb11_svc.inf_amd64_2\thx_rznb11_svc.exe"
    )));
    let changed = check(&updated);
    assert!(changed.is_available(), "{:?}", changed.error);
    assert_ne!(
        changed.driver_stack_identity,
        admission.driver_stack_identity
    );
}

#[test]
fn every_profile_is_recognized_by_its_exact_product_name() {
    for profile in &PROFILES {
        let mut host = admitted();
        host.names = names(profile.product_name);
        host.controller = Ok(true);
        let admission = check(&host);
        assert_eq!(admission.availability, Availability::ControllerActive);
        assert_eq!(admission.profile, Some(profile));
    }
}

#[test]
fn the_host_order_and_messages_follow_managed() {
    let mut host = admitted();
    host.interactive = Ok(false);
    assert_eq!(
        refused(&check(&host)),
        (
            Availability::UnsupportedModel,
            "THX audio requires an interactive Windows user session.",
            None
        )
    );

    for names in [
        names("Blade 16 - RZ09-0529"),
        HostNames {
            system_product: Some("Blade 14 - RZ09-0530".into()),
            ..names("Blade 16 - RZ09-0528")
        },
        HostNames {
            bios_manufacturer: Some("razer".into()),
            ..names("Blade 16 - RZ09-0528")
        },
        HostNames::default(),
    ] {
        let mut host = admitted();
        host.names = names;
        assert_eq!(
            refused(&check(&host)),
            (Availability::UnsupportedModel, UNVERIFIED_HOST, None)
        );
        assert_eq!(host.identity_checks.get(), 0);
    }

    let mut host = admitted();
    host.names = names("Blade 15 Base Model (Early 2020) - RZ09-0328");
    assert_eq!(
        refused(&check(&host)),
        (Availability::UnsupportedModel, EXCLUDED[0].1, None)
    );

    let mut host = admitted();
    host.identities = Ok(false);
    assert_eq!(
        refused(&check(&host)),
        (Availability::UnsupportedModel, UNVERIFIED_HOST, None)
    );

    let mut host = admitted();
    host.controller = Ok(true);
    host.native = NativeComponent::Missing;
    assert_eq!(
        refused(&check(&host)),
        (
            Availability::ControllerActive,
            CONTROLLER_ACTIVE,
            Some("RZ09-0528")
        )
    );
}

#[test]
fn an_admitted_legacy_stack_is_writable_without_a_native_component() {
    let host = legacy();
    let admission = check(&host);
    assert!(admission.is_available(), "{:?}", admission.error);
    assert_eq!(admission.availability, Availability::Available);
    assert!(admission.mutation_allowed);
    // Managed `RequiresEndpointProbe` is V4 only.
    assert!(!admission.requires_endpoint_probe);
    assert_eq!(admission.profile.unwrap().model_number, "RZ09-0483");
    assert_eq!(admission.driver_stack_identity.len(), 64);
    assert_eq!(host.legacy_apo_reads.get(), 1);

    // The registered APO is a catalog member: another reviewed APO file
    // changes the identity, and the expanded path is what is checked.
    let mut sse2 = legacy();
    let apo = r"C:\Windows\System32\thxoutapo-sse2-v2.6.dll";
    sse2.files.push(apo.into());
    sse2.legacy_apo = Ok(apo.into());
    let changed = check(&sse2);
    assert!(changed.is_available(), "{:?}", changed.error);
    assert_ne!(
        changed.driver_stack_identity,
        admission.driver_stack_identity
    );

    // Both reviewed APO hardware IDs bind the APO package.
    let mut avx2 = legacy();
    avx2.nodes[2].hardware_ids = vec![r"SWC\VEN_THX&CID_THXAPO".into()];
    assert!(check(&avx2).is_available());
    avx2.nodes[2].hardware_ids = vec![r"SWC\VEN_THX&AID_RZNB11APO4".into()];
    assert_eq!(
        refused(&check(&avx2)),
        (
            Availability::LegacyComponentsUnavailable,
            "The installed THX APO package is missing, ambiguous, or not bound to the exact codec.",
            Some("RZ09-0483")
        )
    );
}

#[test]
fn every_legacy_model_is_admitted_by_its_own_codec() {
    for model in ["RZ09-0482", "RZ09-0483", "RZ09-0484"] {
        let profile = PROFILES
            .iter()
            .find(|profile| profile.model_number == model)
            .unwrap();
        let mut host = legacy();
        host.names = names(profile.product_name);
        host.nodes[0].hardware_ids = vec![profile.codec_hardware_ids[0].into()];
        let admission = check(&host);
        assert!(admission.is_available(), "{model}: {:?}", admission.error);
        assert_eq!(admission.profile, Some(profile));
    }
    // Another legacy model's codec does not bind RZ09-0482.
    let mut host = legacy();
    host.names = names(PROFILES[3].product_name);
    assert_eq!(
        refused(&check(&host)),
        (
            Availability::LegacyComponentsUnavailable,
            "The exact THX codec binding is absent.",
            Some("RZ09-0482")
        )
    );
}

#[test]
fn the_registered_legacy_apo_must_be_a_present_reviewed_file() {
    let unavailable = "The registered legacy THX APO is unavailable.";
    // Each is refused by its own condition: a relative or unexpanded path
    // even when a file of that name exists.
    for (registered, present) in [
        ("", false),
        ("   ", false),
        (r"THXOutAPO-AVX2-v2.6.dll", true),
        (r"System32\THXOutAPO-AVX2-v2.6.dll", true),
        (r"%SystemRoot%\System32\THXOutAPO-AVX2-v2.6.dll", true),
        (
            r"C:\Windows\System32\Missing\THXOutAPO-AVX2-v2.6.dll",
            false,
        ),
    ] {
        let mut host = legacy();
        if present {
            host.files.push(registered.into());
        }
        host.legacy_apo = Ok(registered.into());
        assert_eq!(
            refused(&check(&host)),
            (
                Availability::LegacyComponentsUnavailable,
                unavailable,
                Some("RZ09-0483")
            ),
            "{registered}"
        );
    }
    let mut host = legacy();
    let other = r"C:\Windows\System32\THXOutAPO-v4.dll";
    host.files.push(other.into());
    host.legacy_apo = Ok(other.into());
    assert_eq!(
        refused(&check(&host)).1,
        "The registered legacy THX APO does not match the admitted API contract."
    );

    // An unreadable registration is an admission fault of the legacy
    // profile, read before the service.
    let mut host = legacy();
    host.legacy_apo = Err(Fault::Win32(5));
    host.service = Err(Fault::Win32(1060));
    assert_eq!(
        refused(&check(&host)),
        (
            Availability::LegacyComponentsUnavailable,
            "THX audio admission could not be verified: Win32Exception.",
            Some("RZ09-0483")
        )
    );
}

#[test]
fn the_legacy_service_must_run_from_its_bound_binary() {
    let mut host = legacy();
    host.service = Ok(None);
    assert_eq!(
        refused(&check(&host)),
        (
            Availability::LegacyComponentsUnavailable,
            "THX service VSSrv is not running.",
            Some("RZ09-0483")
        )
    );
    let mut host = legacy();
    host.service = Ok(Some(r"C:\Program Files\THX\VSSrv.exe".into()));
    assert_eq!(
        refused(&check(&host)).1,
        "The running THX service does not use VSSrv.exe."
    );
}

#[test]
fn component_failures_name_the_missing_part() {
    let mut host = admitted();
    host.native = NativeComponent::Missing;
    assert_eq!(
        refused(&check(&host)).1,
        "The pinned THX native component ThxV4Native_v1.1.1.0.dll is missing."
    );
    host.native = NativeComponent::Incompatible;
    assert_eq!(
        refused(&check(&host)),
        (
            Availability::ComponentsUnavailable,
            "The pinned THX native component ThxV4Native_v1.1.1.0.dll is incompatible or unreadable.",
            Some("RZ09-0528")
        )
    );

    let mut host = admitted();
    host.service = Ok(None);
    assert_eq!(
        refused(&check(&host)).1,
        "THX service thx_rznb11_service is not running."
    );
    // Managed reads no inventory for a stopped service, so an unreadable
    // inventory cannot mask its absence.
    host.inventory_fault = Some(Fault::Win32(5));
    assert_eq!(
        refused(&check(&host)).1,
        "THX service thx_rznb11_service is not running."
    );
    let mut host = admitted();
    host.inventory_fault = Some(Fault::Win32(5));
    assert_eq!(
        refused(&check(&host)).1,
        "The installed THX API packages could not be verified (Win32 error 5 (0x00000005))."
    );

    let mut host = admitted();
    host.catalog_fault = Some(Fault::Cryptographic(
        "Windows rejected driver catalog member trust (0x800B0109).".into(),
    ));
    assert_eq!(
        refused(&check(&host)).1,
        "The installed THX service package thx_rznb11_svc.inf failed catalog trust \
         (Windows rejected driver catalog member trust (0x800B0109).)."
    );

    let mut host = admitted();
    host.nodes.remove(2);
    assert_eq!(
        refused(&check(&host)).1,
        "The installed THX APO package is missing, ambiguous, or not bound to the exact codec."
    );
}

/// The service is read twice: once for the package binding and once for
/// the running check. A service replaced between them is refused.
struct Replaced(ScriptedHost, Cell<usize>);

impl PackageFiles for Replaced {
    fn file_exists(&self, path: &str) -> bool {
        self.0.file_exists(path)
    }
    fn catalogs(&self, root: &str) -> Result<Vec<String>, Fault> {
        self.0.catalogs(root)
    }
    fn verify_catalog_members(&self, catalog: &str, members: &[&str]) -> Result<String, Fault> {
        self.0.verify_catalog_members(catalog, members)
    }
}

impl Host for Replaced {
    fn interactive_user(&self) -> Result<bool, Fault> {
        self.0.interactive_user()
    }
    fn host_names(&self) -> Result<HostNames, Fault> {
        self.0.host_names()
    }
    fn device_identities(&self, profile: &Profile) -> Result<bool, Fault> {
        self.0.device_identities(profile)
    }
    fn competing_controller(&self) -> Result<bool, Fault> {
        self.0.competing_controller()
    }
    fn native_component(&self) -> NativeComponent {
        self.0.native_component()
    }
    fn legacy_apo_path(&self) -> Result<String, Fault> {
        self.0.legacy_apo_path()
    }
    fn running_service_binary(&self, _: &str) -> Result<Option<String>, Fault> {
        self.1.set(self.1.get() + 1);
        Ok(Some(if self.1.get() == 1 {
            service_binary()
        } else {
            r"C:\Program Files\Other\thx_rznb11_svc.exe".into()
        }))
    }
    fn driver_inventory(&self) -> Result<Vec<Node>, Fault> {
        self.0.driver_inventory()
    }
}

#[test]
fn a_service_replaced_after_binding_is_refused() {
    let admission = check(&Replaced(admitted(), Cell::new(0)));
    assert_eq!(
        refused(&admission),
        (
            Availability::ComponentsUnavailable,
            "THX service thx_rznb11_service is missing, stopped, or does not match thx_rznb11_svc.exe.",
            Some("RZ09-0528")
        )
    );
}

#[test]
fn faults_map_by_how_far_admission_got() {
    let mut host = admitted();
    host.interactive = Err(Fault::Win32(5));
    assert_eq!(
        refused(&check(&host)),
        (
            Availability::UnsupportedModel,
            "THX audio admission could not be verified: Win32Exception.",
            None
        )
    );
    let mut host = admitted();
    host.identities = Err(Fault::Other("InvalidOperationException"));
    assert_eq!(
        refused(&check(&host)),
        (
            Availability::ComponentsUnavailable,
            "THX audio admission could not be verified: InvalidOperationException.",
            Some("RZ09-0528")
        )
    );
    let mut host = admitted();
    host.names = names("Blade 18 - RZ09-0484");
    host.controller = Err(Fault::Win32(6));
    assert_eq!(
        refused(&check(&host)),
        (
            Availability::LegacyComponentsUnavailable,
            "THX audio admission could not be verified: Win32Exception.",
            Some("RZ09-0484")
        )
    );
    // A service query fault during package capture is the capture's own
    // rejection, not an admission fault.
    let mut host = admitted();
    host.service = Err(Fault::Win32(1060));
    assert_eq!(
        refused(&check(&host)).1,
        "The installed THX API packages could not be verified (Win32 error 1060 (0x00000424))."
    );
}

#[test]
fn identifiers_compare_like_ordinal_ignore_case() {
    let profile = &PROFILES[0];
    assert!(matches_usb(profile, r"USB\VID_1532&PID_02E0"));
    assert!(matches_usb(profile, r"usb\vid_1532&pid_02e0&MI_00\7&1"));
    assert!(matches_usb(profile, r"USB\VID_1532&PID_02E0\serial"));
    assert!(!matches_usb(profile, r"USB\VID_1532&PID_02E01"));
    assert!(!matches_usb(profile, r"USB\VID_1532&PID_02C6"));
    assert!(matches_codec(
        &PROFILES[1],
        [CODEC.to_ascii_lowercase().as_str()]
    ));
    assert!(!matches_codec(&PROFILES[2], [CODEC]));
    // A dotless i compares as itself, not as the `I` it upper-cases to.
    assert!(!matches_codec(
        &PROFILES[1],
        [CODEC.replacen('I', "\u{131}", 1).as_str()]
    ));
}

#[test]
fn text_compares_as_managed_s_recorded_ordinal_ignore_case() {
    const VECTORS: &str = include_str!("../../../../tests/data/thx-helper-legacy-vectors.json");
    let vectors: serde_json::Value = serde_json::from_str(VECTORS).unwrap();
    let rows = vectors["ordinalIgnoreCase"].as_array().unwrap();
    assert!(rows.len() > 20, "{} rows", rows.len());
    for row in rows {
        let (left, right) = (
            row["left"].as_str().unwrap(),
            row["right"].as_str().unwrap(),
        );
        let equal = row["equal"].as_bool().unwrap();
        assert_eq!(eq_ci(left, right), equal, "{row}");
        assert_eq!(eq_ci(right, left), equal, "{row}");
    }
}

#[test]
fn the_legacy_apo_key_is_managed_s() {
    const VECTORS: &str = include_str!("../../../../tests/data/thx-helper-legacy-vectors.json");
    let vectors: serde_json::Value = serde_json::from_str(VECTORS).unwrap();
    assert_eq!(vectors["adapter"]["legacyApoKey"], LEGACY_APO_KEY);
}
