use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    io,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

#[cfg(any(test, feature = "hid-identity-compile-check"))]
mod hid_lease;
#[cfg(all(windows, any(test, feature = "service-hardware-compile-check")))]
#[allow(unused_imports)] // Shared with the standalone discovery binary.
pub(crate) use hid_lease::performance;
#[cfg(all(windows, test))]
#[allow(unused_imports)] // Consumed by the service host's test harness.
pub(crate) use hid_lease::tests::service_fixture;
mod pnp;
#[cfg(test)]
mod probe_inventory;
#[cfg(test)]
mod tests;
#[cfg(all(
    windows,
    any(not(test), feature = "firmware-performance-compile-check")
))]
pub(crate) mod windows;

const MAX_INTERFACES: usize = 4096;
const MAX_REGISTRY_TEXT: usize = 256;
const INVENTORY: &str = include_str!(
    "../../../../tests/OpenBlade.Protocol.Tests/Fixtures/windows-rust-model-evidence-inventory.json"
);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Inventory<'a> {
    schema_version: u8,
    #[serde(borrow)]
    shared_registry_product_names: Vec<&'a str>,
    #[serde(borrow)]
    models: Vec<Model<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Model<'a> {
    model_number: &'a str,
    windows_registry_product_name: &'a str,
    usb_vendor_id: &'a str,
    usb_product_id: &'a str,
    support_basis: &'a str,
    windows_control_usage: Option<(u16, u16)>,
}

impl Inventory<'static> {
    /// The embedded inventory, parsed on first use. It never changes, so a
    /// failed parse would fail the same way again and is not kept.
    fn load() -> io::Result<&'static Self> {
        static PARSED: OnceLock<Inventory<'static>> = OnceLock::new();
        if let Some(inventory) = PARSED.get() {
            return Ok(inventory);
        }
        let inventory = Self::parse()?;
        Ok(PARSED.get_or_init(|| inventory))
    }

    fn parse() -> io::Result<Self> {
        let inventory: Self = serde_json::from_str(INVENTORY)?;
        // The USB product is a model's only identity of its own: Razer gave
        // one model number and some Windows product names to several laptops.
        let mut names = HashSet::new();
        let mut devices = HashSet::new();
        let shared = |name: &str| inventory.shared_registry_product_names.contains(&name);
        let valid = inventory.schema_version == 4
            && !inventory.models.is_empty()
            && inventory.models.iter().all(|model| {
                !model.model_number.is_empty()
                    && (names.insert(model.windows_registry_product_name)
                        || shared(model.windows_registry_product_name))
                    && model
                        .device_id()
                        .is_some_and(|device| devices.insert(device))
                    && match model.support_basis {
                        "PhysicallyValidated" => model.windows_control_usage.is_some(),
                        "SourceReviewed" => model.windows_control_usage.is_none(),
                        _ => false,
                    }
            });
        if !valid {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Windows model projection",
            ));
        }
        Ok(inventory)
    }
}

impl Inventory<'_> {
    /// The catalog's USB vendors, protected in every scan: an interface of
    /// one is ruled out only by IDs the grammar reads in full.
    fn vendors(&self) -> Vec<u16> {
        let mut vendors: Vec<u16> = self
            .models
            .iter()
            .filter_map(|model| Some(model.device_id()?.0))
            .collect();
        vendors.sort_unstable();
        vendors.dedup();
        vendors
    }
}

impl Model<'_> {
    fn device_id(&self) -> Option<(u16, u16)> {
        Some((
            pnp::hex(self.usb_vendor_id, 4)?,
            pnp::hex(self.usb_product_id, 4)?,
        ))
    }
}

/// Managed `RazerBladeModelCatalog.Describe(text, null)?.ModelNumber`: the
/// longest catalog model number that the trimmed `text` starts with, ignoring
/// ASCII case. The longest wins because a SKU such as RZ09-03135 is a model of
/// its own beside RZ09-0313. The number may still name several USB products, so
/// it never selects a device. The catalog is the model inventory; an invalid
/// inventory is an error rather than an unknown model.
#[allow(dead_code)] // The standalone discovery binary does not look a number up by text.
pub(crate) fn catalog_number(text: &str) -> io::Result<Option<&'static str>> {
    let text = text.trim();
    let starts_with = |number: &str| {
        text.get(..number.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(number))
    };
    Ok(Inventory::load()?
        .models
        .iter()
        .map(|model| model.model_number)
        .filter(|number| starts_with(number))
        .max_by_key(|number| number.len()))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "state", content = "value")]
enum RegistryText {
    Present(String),
    Missing,
    Malformed,
    Unavailable,
}

impl RegistryText {
    fn value(&self) -> Option<&str> {
        match self {
            Self::Present(value) => Some(value),
            _ => None,
        }
    }

    fn state(&self) -> TextState {
        match self {
            Self::Present(_) => TextState::Present,
            Self::Missing => TextState::Missing,
            Self::Malformed => TextState::Malformed,
            Self::Unavailable => TextState::Unavailable,
        }
    }

    fn from_utf16(units: &[u16]) -> Self {
        let Some(text) = units.strip_suffix(&[0]) else {
            return Self::Malformed;
        };
        if text.len() > MAX_REGISTRY_TEXT {
            return Self::Malformed;
        }
        match String::from_utf16(text) {
            Ok(text) if text.chars().any(char::is_control) => Self::Malformed,
            Ok(text) if text.trim().is_empty() => Self::Missing,
            Ok(text) => Self::Present(text),
            Err(_) => Self::Malformed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum TextState {
    Present,
    Missing,
    Malformed,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Platform {
    Supported,
    Unsupported,
    Unavailable,
}

#[derive(Clone)]
struct RegistrySource {
    manufacturer: RegistryText,
    product_name: RegistryText,
}

#[derive(Clone)]
struct HostObservation {
    platform: Platform,
    bios: RegistrySource,
    system_information: RegistrySource,
    sku: RegistryText,
    bios_version: RegistryText,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "state"
)]
enum HostMatch<'a> {
    Incomplete {
        bios_manufacturer: TextState,
        bios_product_name: TextState,
        system_manufacturer: TextState,
        system_product_name: TextState,
    },
    Contradictory,
    Unknown,
    /// Several laptops carry this product name. Only an exact USB product in a
    /// complete scan identifies one.
    SharedName {
        sku: &'a RegistryText,
        bios_version: &'a RegistryText,
    },
    Matched {
        model_number: &'a str,
        support_basis: &'a str,
        sku: &'a RegistryText,
        bios_version: &'a RegistryText,
    },
}

/// The catalog rows with a supported host's exact Windows product name.
#[derive(Default)]
struct HostModels<'a> {
    rows: Vec<&'a Model<'a>>,
    /// The name is the only row's own, so it identifies the model by itself.
    named: bool,
}

impl<'a> HostModels<'a> {
    /// Managed `ExperimentalBladeFactory`: a name that several laptops carry
    /// identifies none until exactly one of the rows' USB products is present.
    /// Here only a complete scan can show that the others are absent. A caller
    /// that identified a model before compares it, so it must stay the same.
    fn identify(&self, scan: &Scan) -> Option<&'a Model<'a>> {
        if self.named {
            return self.rows.first().copied();
        }
        if scan.state != ScanState::Complete {
            return None;
        }
        let mut present = self.rows.iter().copied().filter(|model| {
            let device = model.device_id();
            scan.interfaces
                .values()
                .any(|(_, _, facts)| facts.as_ref().and_then(pnp::Facts::device) == device)
        });
        present.next().filter(|_| present.next().is_none())
    }
}

impl HostObservation {
    fn resolve<'a>(&'a self, inventory: &'a Inventory<'a>) -> (HostMatch<'a>, HostModels<'a>) {
        let (
            Some(bios_manufacturer),
            Some(bios_product),
            Some(system_manufacturer),
            Some(system_product),
        ) = (
            self.bios.manufacturer.value(),
            self.bios.product_name.value(),
            self.system_information.manufacturer.value(),
            self.system_information.product_name.value(),
        )
        else {
            return (
                HostMatch::Incomplete {
                    bios_manufacturer: self.bios.manufacturer.state(),
                    bios_product_name: self.bios.product_name.state(),
                    system_manufacturer: self.system_information.manufacturer.state(),
                    system_product_name: self.system_information.product_name.state(),
                },
                HostModels::default(),
            );
        };
        if bios_manufacturer != system_manufacturer || bios_product != system_product {
            return (HostMatch::Contradictory, HostModels::default());
        }
        let rows: Vec<&Model<'_>> = inventory
            .models
            .iter()
            .filter(|model| {
                bios_manufacturer == "Razer" && bios_product == model.windows_registry_product_name
            })
            .collect();
        let named = !inventory
            .shared_registry_product_names
            .contains(&bios_product);
        let host_match = match rows.first() {
            Some(model) if named => HostMatch::Matched {
                model_number: model.model_number,
                support_basis: model.support_basis,
                sku: &self.sku,
                bios_version: &self.bios_version,
            },
            Some(_) => HostMatch::SharedName {
                sku: &self.sku,
                bios_version: &self.bios_version,
            },
            None => HostMatch::Unknown,
        };
        let models = if self.platform == Platform::Supported {
            HostModels { rows, named }
        } else {
            HostModels::default()
        };
        (host_match, models)
    }
}

#[derive(Clone)]
struct Interface {
    // Windows supplies this opaque interface name. It is never parsed; only the
    // firmware touchpad read receives it, to open the selected interface.
    path: String,
    hardware_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum ScanState {
    Complete,
    Incomplete,
    Unavailable,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum CandidateState {
    NotEvaluated,
    None,
    SingleUnresolved,
    Ambiguous,
    Incomplete,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct CandidateCounts {
    matching_hints: usize,
    missing_usage_hint: usize,
    wrong_usage_hint: usize,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct HidEvidence {
    inventory: ScanState,
    interface_count: usize,
    unreadable_interfaces: usize,
    duplicate_interfaces: usize,
    candidates: CandidateState,
    counts: Option<CandidateCounts>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot<'a> {
    schema_version: u8,
    platform: Platform,
    registry_match: HostMatch<'a>,
    hid: HidEvidence,
}

trait DiscoverySource {
    fn read_host(&self, cancelled: &AtomicBool) -> io::Result<HostObservation>;

    // The source emits one row for each present interface, including failed row reads.
    fn scan_hid(
        &self,
        cancelled: &AtomicBool,
        visit: impl FnMut(Option<Interface>) -> io::Result<()>,
    ) -> io::Result<ScanState>;
}

fn check_cancelled(cancelled: &AtomicBool) -> io::Result<()> {
    if cancelled.load(Ordering::Relaxed) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "discovery cancelled",
        ))
    } else {
        Ok(())
    }
}

fn discover(source: &impl DiscoverySource, cancelled: &AtomicBool) -> io::Result<String> {
    check_cancelled(cancelled)?;
    let inventory = Inventory::load()?;
    let host = source.read_host(cancelled)?;
    check_cancelled(cancelled)?;
    let (registry_match, models) = host.resolve(inventory);
    let (hid, _) = discover_hid(source, inventory, &models, cancelled)?;
    let snapshot = serde_json::to_string(&Snapshot {
        schema_version: 1,
        platform: host.platform,
        registry_match,
        hid,
    })?;
    check_cancelled(cancelled)?;
    Ok(snapshot)
}

/// Whether any present HID interface's devnode hardware IDs contain `token`,
/// compared ASCII case-insensitively, for a presence check that opens no
/// interface. Unlike `windows::hid_interfaces`, a row or ID list that cannot
/// be read is an error, as is an incomplete scan: absence is reported only
/// from a complete scan in which every interface's IDs were read.
#[cfg(any(test, feature = "service-hyperboost-v1"))]
fn hardware_id_present(
    source: &impl DiscoverySource,
    cancelled: &AtomicBool,
    token: &str,
) -> io::Result<bool> {
    let token = token.to_ascii_uppercase();
    let mut present = false;
    let state = source.scan_hid(cancelled, |interface| {
        let ids = interface
            .and_then(|interface| interface.hardware_ids)
            .ok_or_else(|| io::Error::other("HID interface hardware IDs are unreadable"))?;
        present |= ids
            .iter()
            .any(|id| id.to_ascii_uppercase().contains(&token));
        Ok(())
    })?;
    if state == ScanState::Complete {
        Ok(present)
    } else {
        Err(io::Error::other("HID enumeration incomplete"))
    }
}

#[cfg(all(windows, not(test), feature = "installed-service-candidate"))]
#[allow(unused_imports)] // The standalone discovery binary also compiles this module.
pub(crate) use status_metadata::{StatusHid, StatusMetadata, observe_status_metadata};

#[cfg(all(windows, not(test), feature = "installed-service-candidate"))]
#[allow(dead_code)]
mod status_metadata {
    use super::*;

    pub(crate) enum StatusMetadata {
        Unsupported,
        Unavailable,
        MatchedHost {
            model: String,
            hid: StatusHid,
            /// `BIOSVersion` as the registry holds it, if it does.
            bios: Option<String>,
        },
    }

    pub(crate) enum StatusHid {
        NoCandidate,
        Candidate,
        Ambiguous,
        Unavailable,
    }

    pub(crate) fn observe_status_metadata(cancel: &AtomicBool) -> io::Result<StatusMetadata> {
        let inventory = Inventory::load()?;
        let host = windows::WindowsMetadata.read_host(cancel)?;
        let (host_match, models) = host.resolve(inventory);
        if models.rows.is_empty() {
            return Ok(match (host.platform, host_match) {
                (Platform::Supported, HostMatch::Unknown) => StatusMetadata::Unsupported,
                _ => StatusMetadata::Unavailable,
            });
        }
        // A SetupAPI/PnP hint does not open a device or verify a lease.
        let found = discover_hid(&windows::WindowsMetadata, inventory, &models, cancel);
        let named = models.rows.first().filter(|_| models.named).copied();
        let model = match &found {
            Ok((_, selected)) => selected.as_ref().map(|selected| selected.model),
            // A host its name identifies stays known when its devices do not.
            Err(_) => named,
        };
        let hid = match found {
            Ok((evidence, _)) => match evidence.candidates {
                CandidateState::None => StatusHid::NoCandidate,
                CandidateState::SingleUnresolved => StatusHid::Candidate,
                CandidateState::Ambiguous => StatusHid::Ambiguous,
                CandidateState::NotEvaluated | CandidateState::Incomplete => StatusHid::Unavailable,
            },
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(error),
            Err(_) => StatusHid::Unavailable,
        };
        Ok(match model {
            Some(model) => StatusMetadata::MatchedHost {
                model: model.model_number.to_owned(),
                hid,
                bios: host.bios_version.value().map(str::to_owned),
            },
            None => StatusMetadata::Unavailable,
        })
    }
}

#[cfg_attr(
    not(any(test, feature = "hid-identity-compile-check")),
    allow(dead_code)
)]
struct CandidateHint {
    path: String,
    facts: pnp::Facts,
}

/// One bounded HID scan: every interface by its case-folded path, with its
/// PnP facts, or none when unreadable or contradicted by a duplicate, and its
/// position in the order Windows lists them.
struct Scan {
    state: ScanState,
    interface_count: usize,
    unreadable_interfaces: usize,
    duplicate_interfaces: usize,
    interfaces: HashMap<String, (usize, String, Option<pnp::Facts>)>,
}

fn scan(
    source: &impl DiscoverySource,
    inventory: &Inventory<'_>,
    cancelled: &AtomicBool,
) -> io::Result<Scan> {
    let protected = inventory.vendors();
    let mut interfaces = HashMap::new();
    let mut interface_count = 0;
    let mut unreadable_interfaces = 0;
    let mut duplicate_interfaces = 0;
    let scan = source.scan_hid(cancelled, |interface| {
        check_cancelled(cancelled)?;
        if interface_count == MAX_INTERFACES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HID enumeration limit exceeded",
            ));
        }
        interface_count += 1;
        let Some(interface) = interface else {
            unreadable_interfaces += 1;
            return Ok(());
        };
        let facts = interface
            .hardware_ids
            .as_deref()
            .and_then(|ids| pnp::facts(ids, &protected));
        if facts.is_none() {
            unreadable_interfaces += 1;
        }
        match interfaces.entry(interface.path.to_ascii_uppercase()) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert((interface_count, interface.path, facts));
            }
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                duplicate_interfaces += 1;
                if entry.get().2 != facts {
                    entry.get_mut().2 = None;
                }
            }
        }
        Ok(())
    })?;
    check_cancelled(cancelled)?;

    let state = if scan == ScanState::Complete
        && (unreadable_interfaces != 0 || duplicate_interfaces != 0)
    {
        ScanState::Incomplete
    } else {
        scan
    };
    Ok(Scan {
        state,
        interface_count,
        unreadable_interfaces,
        duplicate_interfaces,
        interfaces,
    })
}

/// The model one scan identifies, and its only control candidate, if any.
struct Discovered<'a> {
    #[cfg_attr(
        not(any(test, feature = "hid-identity-compile-check")),
        allow(dead_code)
    )]
    model: &'a Model<'a>,
    #[cfg_attr(
        not(any(test, feature = "hid-identity-compile-check")),
        allow(dead_code)
    )]
    hint: Option<CandidateHint>,
}

fn discover_hid<'a>(
    source: &impl DiscoverySource,
    inventory: &Inventory<'_>,
    models: &HostModels<'a>,
    cancelled: &AtomicBool,
) -> io::Result<(HidEvidence, Option<Discovered<'a>>)> {
    let scan = scan(source, inventory, cancelled)?;
    let model = models.identify(&scan);
    let expected_id = model.and_then(Model::device_id);
    let Scan {
        state,
        interface_count,
        unreadable_interfaces,
        duplicate_interfaces,
        interfaces,
    } = scan;
    let mut hint = None;
    let counts = model.zip(expected_id).map(|(model, expected_id)| {
        let mut counts = CandidateCounts {
            matching_hints: 0,
            missing_usage_hint: 0,
            wrong_usage_hint: 0,
        };
        for (_, path, facts) in interfaces.into_values() {
            let Some(facts) = facts.filter(|facts| facts.device() == Some(expected_id)) else {
                continue;
            };
            match (model.windows_control_usage, facts.usage) {
                (Some(_), None) => counts.missing_usage_hint += 1,
                (Some(expected), Some(usage)) if usage != expected => counts.wrong_usage_hint += 1,
                _ => {
                    counts.matching_hints += 1;
                    hint = Some(CandidateHint { path, facts });
                }
            }
        }
        counts
    });
    let candidates = match &counts {
        None => CandidateState::NotEvaluated,
        Some(counts) if counts.matching_hints > 1 => CandidateState::Ambiguous,
        Some(counts) if state != ScanState::Complete || counts.missing_usage_hint > 0 => {
            CandidateState::Incomplete
        }
        Some(counts) if counts.matching_hints == 1 => CandidateState::SingleUnresolved,
        Some(_) => CandidateState::None,
    };
    let hint = hint.filter(|_| candidates == CandidateState::SingleUnresolved);
    Ok((
        HidEvidence {
            inventory: state,
            interface_count,
            unreadable_interfaces,
            duplicate_interfaces,
            candidates,
            counts,
        },
        model.map(|model| Discovered { model, hint }),
    ))
}

/// The one model of `models` and every HID interface of its exact device
/// whose PnP usage hint is `usage`, sorted by path, from one complete scan. An incomplete scan, or
/// an interface of the device without a usage hint, fails closed, as it
/// leaves the control candidate `Incomplete`; the caller selects among the
/// candidates by their opened metadata.
#[cfg_attr(not(feature = "service-lighting-v1"), allow(dead_code))]
fn discover_role<'a>(
    source: &impl DiscoverySource,
    inventory: &Inventory<'_>,
    models: &HostModels<'a>,
    usage: (u16, u16),
    cancelled: &AtomicBool,
) -> io::Result<(&'a Model<'a>, Vec<CandidateHint>)> {
    let scan = scan(source, inventory, cancelled)?;
    if scan.state != ScanState::Complete {
        return Err(role_refused("HID inventory is incomplete"));
    }
    let model = models
        .identify(&scan)
        .ok_or_else(|| role_refused("no exact USB product identifies the host model"))?;
    let expected_id = model
        .device_id()
        .ok_or_else(|| role_refused("no exact HID device ID"))?;
    let mut hints = Vec::new();
    for (_, path, facts) in scan.interfaces.into_values() {
        let Some(facts) = facts.filter(|facts| facts.device() == Some(expected_id)) else {
            continue;
        };
        match facts.usage {
            None => return Err(role_refused("an exact HID interface has no usage hint")),
            Some(found) if found == usage => hints.push(CandidateHint { path, facts }),
            Some(_) => {}
        }
    }
    hints.sort_by_cached_key(|hint| hint.path.to_ascii_uppercase());
    Ok((model, hints))
}

fn role_refused(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}
