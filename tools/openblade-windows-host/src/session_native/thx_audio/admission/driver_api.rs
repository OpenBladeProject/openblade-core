//! Managed `WindowsThxDriverApiDiscovery` for the V4 and legacy 2.6.5
//! stacks: binds the THX service and APO APIs to present exact-codec SWC
//! devnodes and their Windows-trusted DriverStore catalogs. The legacy APO
//! is the file its HKLM COM registration names, which must be one of the
//! package's two reviewed APO files and a member of the APO catalog. Builds
//! and bytes are observations only: the runtime identity changes when an
//! update lands, which invalidates the helper's registrations, but no build
//! is allowlisted.
use super::{Backend, Fault, Host, Profile, eq_ci, matches_codec, simple_upper};
use crate::driver_trust::paths::{combine, file_name, full_path, is_fully_qualified, parent};
use sha2::{Digest, Sha256};

/// Managed `MaximumDevices`.
pub(super) const MAXIMUM_DEVICES: usize = 8192;
/// `Legacy265Stack`'s `thxrtapo.inf` `.dll` files, in order: the APOs the
/// legacy COM registration may name.
const LEGACY_APOS: [&str; 2] = ["THXOutAPO-AVX2-v2.6.dll", "THXOutAPO-SSE2-v2.6.dll"];

/// Managed `ThxDriverApiNode`: one relevant present devnode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Node {
    pub(crate) id: String,
    pub(crate) parent: String,
    pub(crate) hardware_ids: Vec<String>,
    pub(crate) status: u32,
    pub(crate) problem: u32,
    /// The resolved DriverStore INF, or empty without a published INF.
    pub(crate) store_inf: String,
}

/// The package file reads `Evaluate` makes.
pub(crate) trait PackageFiles {
    /// `File.Exists`.
    fn file_exists(&self, path: &str) -> bool;
    /// Managed `RejectReparseChain(root)` (the root and every ancestor),
    /// then the root's top-level `*.cat` files.
    fn catalogs(&self, root: &str) -> Result<Vec<String>, Fault>;
    /// `WindowsDriverApiTrust.VerifyCatalogMembers` under the Microsoft
    /// Windows Hardware Compatibility Publisher: the package identity.
    fn verify_catalog_members(&self, catalog: &str, members: &[&str]) -> Result<String, Fault>;
}

/// Managed `ThxDriverApiEvidence`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Evidence {
    pub(crate) trusted: bool,
    pub(crate) identity: String,
    pub(crate) service_binary: String,
    pub(crate) error: Option<String>,
}

impl Evidence {
    fn rejected(error: impl Into<String>) -> Self {
        Self {
            trusted: false,
            identity: String::new(),
            service_binary: String::new(),
            error: Some(error.into()),
        }
    }
}

/// `Path.GetFullPath` where the path is a drive path; otherwise unchanged.
pub(super) fn full_or_self(path: &str) -> String {
    full_path(path).unwrap_or_else(|| path.to_owned())
}

/// Managed `Capture`. `registered_apo` is the legacy APO's registered path
/// (managed `GetLegacyApoPath`); a V4 profile passes `None`.
pub(super) fn capture(
    host: &impl Host,
    profile: &Profile,
    registered_apo: Option<&str>,
) -> Evidence {
    // Managed reads the inventory only for a running service, so its
    // absence wins over an inventory failure.
    let inputs =
        host.running_service_binary(profile.service_name)
            .and_then(|binary| match binary {
                None => Ok(None),
                Some(binary) => Ok(Some((binary, host.driver_inventory()?))),
            });
    match inputs {
        Ok(None) => Evidence::rejected(format!(
            "THX service {} is not running.",
            profile.service_name
        )),
        Ok(Some((binary, nodes))) => evaluate(host, profile, &nodes, &binary, registered_apo),
        Err(fault) => Evidence::rejected(format!(
            "The installed THX API packages could not be verified ({}).",
            fault.describe()
        )),
    }
}

struct Contract {
    role: &'static str,
    inf_name: String,
    hardware_ids: Vec<String>,
    service: bool,
    /// The legacy APO contract: its registered APO joins the members.
    registered_apo: bool,
    members: &'static [&'static str],
}

/// Managed `Contracts`.
fn contracts(profile: &Profile) -> [Contract; 2] {
    match profile.backend {
        Backend::Legacy265 => [
            Contract {
                role: "service",
                inf_name: "THXRTSVC.inf".into(),
                hardware_ids: vec![r"SWC\VEN_THX&PID_THXSVC".into()],
                service: true,
                registered_apo: false,
                members: &[],
            },
            Contract {
                role: "APO",
                inf_name: "THXRTAPO.inf".into(),
                hardware_ids: vec![
                    r"SWC\VEN_THX&CID_THXAPO".into(),
                    r"SWC\VEN_THX&CID_THXAPO_SSE2".into(),
                ],
                service: false,
                registered_apo: true,
                members: &[],
            },
        ],
        Backend::V4 => {
            let family: String = profile.product_id.to_ascii_uppercase();
            [
                Contract {
                    role: "service",
                    inf_name: format!("thx_{}_svc.inf", profile.product_id),
                    hardware_ids: vec![format!(r"SWC\VEN_THX&SID_{family}SVC")],
                    service: true,
                    registered_apo: false,
                    members: &[],
                },
                Contract {
                    role: "APO",
                    inf_name: format!("thx_{}_apo4.inf", profile.product_id),
                    hardware_ids: vec![format!(r"SWC\VEN_THX&AID_{family}APO4")],
                    service: false,
                    registered_apo: false,
                    members: profile.apo_members,
                },
            ]
        }
    }
}

/// Managed `Evaluate`'s legacy APO checks: the registered APO's full path,
/// or the rejection.
fn registered_apo_member(
    files: &impl PackageFiles,
    registered: Option<&str>,
) -> Result<String, &'static str> {
    let registered = registered.unwrap_or_default();
    if registered.trim().is_empty()
        || !is_fully_qualified(registered)
        || !files.file_exists(registered)
    {
        return Err("The registered legacy THX APO is unavailable.");
    }
    if !LEGACY_APOS
        .iter()
        .any(|name| eq_ci(name, file_name(registered)))
    {
        return Err("The registered legacy THX APO does not match the admitted API contract.");
    }
    Ok(full_or_self(registered))
}

fn healthy(node: &Node) -> bool {
    node.problem == 0 && node.status & 8 != 0 && !node.store_inf.is_empty()
}

/// Managed `DescendsFromExactCodec`: at most 16 ancestors.
fn descends_from(node: &Node, codecs: &[&Node], nodes: &[Node]) -> bool {
    let mut parent = node.parent.as_str();
    for _ in 0..16 {
        if parent.is_empty() {
            return false;
        }
        if codecs.iter().any(|codec| eq_ci(&codec.id, parent)) {
            return true;
        }
        match nodes.iter().find(|candidate| eq_ci(&candidate.id, parent)) {
            Some(ancestor) if !eq_ci(&ancestor.id, &ancestor.parent) => parent = &ancestor.parent,
            _ => return false,
        }
    }
    false
}

/// Managed `Evaluate`.
pub(crate) fn evaluate(
    files: &impl PackageFiles,
    profile: &Profile,
    nodes: &[Node],
    service_binary: &str,
    registered_apo: Option<&str>,
) -> Evidence {
    if service_binary.trim().is_empty()
        || !is_fully_qualified(service_binary)
        || !files.file_exists(service_binary)
        || !eq_ci(file_name(service_binary), profile.service_executable)
    {
        return Evidence::rejected(format!(
            "The running THX service does not use {}.",
            profile.service_executable
        ));
    }
    let distinct = nodes.iter().enumerate().all(|(index, node)| {
        !nodes[..index]
            .iter()
            .any(|other| eq_ci(&other.id, &node.id))
    });
    if nodes.len() > MAXIMUM_DEVICES || !distinct {
        return Evidence::rejected("The THX device inventory is oversized or ambiguous.");
    }
    let codecs: Vec<&Node> = nodes
        .iter()
        .filter(|node| {
            healthy(node) && matches_codec(profile, node.hardware_ids.iter().map(String::as_str))
        })
        .collect();
    if codecs.is_empty() {
        return Evidence::rejected("The exact THX codec binding is absent.");
    }
    let service_binary = full_or_self(service_binary);
    let mut identities = Vec::with_capacity(2);
    for contract in contracts(profile) {
        let mut bound: Vec<String> = Vec::new();
        for node in nodes.iter().filter(|node| {
            healthy(node)
                && eq_ci(file_name(&node.store_inf), &contract.inf_name)
                && node
                    .hardware_ids
                    .iter()
                    .any(|id| contract.hardware_ids.iter().any(|known| eq_ci(id, known)))
                && descends_from(node, &codecs, nodes)
        }) {
            let inf = full_or_self(&node.store_inf);
            if !bound.iter().any(|known| eq_ci(known, &inf)) {
                bound.push(inf);
            }
        }
        let [store_inf] = bound.as_slice() else {
            return Evidence::rejected(format!(
                "The installed THX {} package is missing, ambiguous, or not bound to the exact codec.",
                contract.role
            ));
        };
        let Some(root) = parent(store_inf) else {
            return Evidence::rejected(format!(
                "The installed THX {} package {} failed catalog trust (InvalidDataException).",
                contract.role,
                file_name(store_inf)
            ));
        };
        let mut members = vec![store_inf.clone()];
        if contract.service {
            members.push(service_binary.clone());
        }
        if contract.registered_apo {
            match registered_apo_member(files, registered_apo) {
                Ok(apo) => members.push(apo),
                Err(error) => return Evidence::rejected(error),
            }
        }
        for name in contract.members {
            let member = combine(root, name);
            if !files.file_exists(&member) {
                return Evidence::rejected(format!(
                    "The installed THX {} API member {name} is missing.",
                    contract.role
                ));
            }
            members.push(member);
        }
        match verify_bound_package(files, root, &members) {
            Ok(identity) => identities.push(identity),
            Err(fault) => {
                return Evidence::rejected(format!(
                    "The installed THX {} package {} failed catalog trust ({}).",
                    contract.role,
                    file_name(store_inf),
                    fault.describe()
                ));
            }
        }
    }
    // Unsigned API-managed configuration is deliberately excluded: the
    // helper's bounded typed reads establish its compatibility.
    let upper: String = service_binary.chars().map(simple_upper).collect();
    identities.push(upper);
    let digest = Sha256::digest(identities.join("\n").as_bytes());
    Evidence {
        trusted: true,
        identity: digest.iter().map(|byte| format!("{byte:02X}")).collect(),
        service_binary,
        error: None,
    }
}

/// Managed `VerifyBoundPackage`: exactly one top-level catalog in a root
/// without reparse points, and every member in it.
fn verify_bound_package(
    files: &impl PackageFiles,
    root: &str,
    members: &[String],
) -> Result<String, Fault> {
    let catalogs = files.catalogs(root)?;
    let [catalog] = catalogs.as_slice() else {
        return Err(Fault::Other("InvalidDataException"));
    };
    let members: Vec<&str> = members.iter().map(String::as_str).collect();
    files.verify_catalog_members(catalog, &members)
}

#[cfg(test)]
mod tests;
