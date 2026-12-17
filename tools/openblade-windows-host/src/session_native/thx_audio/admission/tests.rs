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
    }
}

impl PackageFiles for ScriptedHost {
    fn file_exists(&self, path: &str) -> bool {
        path.starts_with(STORE)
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

    fn running_service_binary(&self, service: &str) -> Result<Option<String>, Fault> {
        assert_eq!(service, "thx_rznb11_service");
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
fn an_admitted_v4_stack_is_read_only_with_a_stack_identity() {
    let admission = check(&admitted());
    assert!(admission.is_available());
    assert_eq!(admission.availability, Availability::AvailableReadOnly);
    assert!(!admission.mutation_allowed);
    assert!(admission.requires_endpoint_probe);
    assert_eq!(admission.profile.unwrap().model_number, "RZ09-0528");
    assert_eq!(admission.driver_stack_identity.len(), 64);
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
fn the_legacy_models_are_recognized_and_not_served() {
    for model in ["RZ09-0482", "RZ09-0483", "RZ09-0484"] {
        let profile = PROFILES
            .iter()
            .find(|profile| profile.model_number == model)
            .unwrap();
        let mut host = admitted();
        host.names = names(profile.product_name);
        host.native = NativeComponent::Missing;
        assert_eq!(
            refused(&check(&host)),
            (
                Availability::LegacyComponentsUnavailable,
                LEGACY_NOT_SERVED,
                Some(model)
            )
        );
    }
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
    assert!(eq_ci("straße", "STRAßE"));
    assert!(!eq_ci("a", "ab"));
}
