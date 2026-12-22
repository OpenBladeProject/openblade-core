//! The PawnIO admission over a fake machine, against managed
//! `PawnIoRuntimeAdmission`'s outcomes.
use super::{
    Binding, Configuration, Installation, Machine, Service, admission, inspect,
    normalize_driver_path, verify_available,
};
use std::{cell::RefCell, collections::HashMap, io, rc::Rc};

mod legacy;

const WINDOWS: &str = r"C:\Windows";
const PACKAGE: &str = r"C:\Windows\System32\DriverStore\FileRepository\pawnio.inf_amd64_0123abcd";
const IDENTITY: &str = "sha256:pawnio-catalog";

type Calls = Rc<RefCell<Vec<String>>>;

#[derive(Clone)]
struct FakeService {
    configuration: Configuration,
    state: u32,
    /// The state query fails.
    state_unreadable: bool,
    calls: Calls,
}

impl Service for FakeService {
    fn configuration(&self) -> io::Result<Configuration> {
        self.calls.borrow_mut().push("configuration".into());
        Ok(self.configuration.clone())
    }

    fn state(&self) -> io::Result<u32> {
        self.calls.borrow_mut().push("state".into());
        if self.state_unreadable {
            return Err(io::Error::other("The service status is unavailable."));
        }
        Ok(self.state)
    }
}

/// An installed, trusted, running PawnIO unless a test changes it.
struct Fake {
    service: Option<FakeService>,
    registered: bool,
    instances: Vec<String>,
    /// The device list query fails.
    instances_unreadable: bool,
    located: HashMap<String, (u32, u32)>,
    bindings: HashMap<String, Binding>,
    status: u32,
    trusted: bool,
    program_files: Option<String>,
    driver_exists: bool,
    /// The content identity of a driver Microsoft signed itself.
    embedded: Option<String>,
    calls: Calls,
}

impl Fake {
    fn installed() -> Self {
        let calls = Calls::default();
        Self {
            service: Some(FakeService {
                configuration: Configuration {
                    service_type: 1,
                    start_type: 3,
                    image_path: r"\SystemRoot\System32\DriverStore\FileRepository\pawnio.inf_amd64_0123abcd\PawnIO.sys".into(),
                },
                state: 4,
                state_unreadable: false,
                calls: calls.clone(),
            }),
            registered: true,
            instances: vec!["0000".into()],
            instances_unreadable: false,
            located: HashMap::from([(r"ROOT\PawnIO\0000".into(), (0, 7))]),
            bindings: HashMap::from([(
                "0000".into(),
                Binding {
                    service: Some("PawnIO".into()),
                    hardware_ids: Some(vec![r"ROOT\PAWNIO".into()]),
                },
            )]),
            status: 0,
            trusted: true,
            program_files: Some(r"C:\Program Files".into()),
            driver_exists: true,
            embedded: None,
            calls,
        }
    }

    /// No service, registration or device registry key.
    fn absent() -> Self {
        Self {
            service: None,
            registered: false,
            instances: Vec::new(),
            located: HashMap::new(),
            bindings: HashMap::new(),
            ..Self::installed()
        }
    }

    fn pawnio(&mut self) -> &mut FakeService {
        self.service.as_mut().unwrap()
    }

    fn called(&self, call: &str) -> bool {
        self.calls.borrow().iter().any(|made| made == call)
    }
}

impl Machine for Fake {
    type Service = FakeService;

    fn windows(&self) -> io::Result<String> {
        Ok(WINDOWS.into())
    }

    fn program_files(&self) -> io::Result<String> {
        self.program_files
            .clone()
            .ok_or_else(|| io::ErrorKind::PermissionDenied.into())
    }

    fn service(&self) -> io::Result<Option<FakeService>> {
        Ok(self.service.clone())
    }

    fn uninstall_registered(&self) -> io::Result<bool> {
        Ok(self.registered)
    }

    fn instances(&self) -> io::Result<Vec<String>> {
        if self.instances_unreadable {
            return Err(io::Error::other("The device list is unavailable."));
        }
        Ok(self.instances.clone())
    }

    fn locate(&self, id: &str) -> (u32, u32) {
        self.calls.borrow_mut().push(format!("locate {id}"));
        self.located.get(id).copied().unwrap_or((0x0D, 0))
    }

    fn binding(&self, instance: &str) -> io::Result<Option<Binding>> {
        self.calls.borrow_mut().push(format!("binding {instance}"));
        Ok(self.bindings.get(instance).cloned())
    }

    fn device_status(&self, node: u32) -> u32 {
        self.calls.borrow_mut().push(format!("status {node}"));
        self.status
    }

    fn verify_catalog(&self, catalog: &str, driver: &str) -> io::Result<String> {
        self.calls
            .borrow_mut()
            .push(format!("catalog {catalog} {driver}"));
        if self.trusted {
            Ok(IDENTITY.into())
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "The catalog signer is not trusted.",
            ))
        }
    }

    fn file_exists(&self, path: &str) -> bool {
        self.calls.borrow_mut().push(format!("exists {path}"));
        self.driver_exists
    }

    fn verify_embedded_signature(&self, driver: &str) -> io::Result<String> {
        self.calls.borrow_mut().push(format!("embedded {driver}"));
        self.embedded
            .clone()
            .ok_or_else(|| io::Error::other("The driver is not signed by Microsoft."))
    }
}

fn refusal(machine: &Fake) -> String {
    inspect(machine).unwrap_err().to_string()
}

#[test]
fn a_trusted_running_installation_is_admitted() {
    let machine = Fake::installed();
    assert_eq!(
        verify_available(&machine).unwrap(),
        Installation {
            started: true,
            content_identity: IDENTITY.into(),
        }
    );
    assert!(machine.called(&format!(
        r"catalog {PACKAGE}\PawnIO.cat {PACKAGE}\PawnIO.sys"
    )));
    assert!(machine.called("binding 0000"));
    assert!(machine.called("status 7"));
}

#[test]
fn a_stopped_service_is_installed_but_not_available() {
    let mut machine = Fake::installed();
    machine.pawnio().state = 1;
    assert_eq!(
        inspect(&machine).unwrap(),
        Some(Installation {
            started: false,
            content_identity: IDENTITY.into(),
        })
    );
    assert!(
        verify_available(&machine)
            .unwrap_err()
            .to_string()
            .contains("not started")
    );
    // A pending start or stop is not running either.
    machine.pawnio().state = 2;
    assert!(verify_available(&machine).is_err());
}

#[test]
fn no_service_registration_or_present_device_is_absent() {
    let mut machine = Fake::absent();
    assert_eq!(inspect(&machine).unwrap(), None);
    assert_eq!(
        verify_available(&machine).unwrap_err().to_string(),
        "PawnIO is not installed."
    );
    // A disconnected device registration is not an installation.
    machine.instances = vec!["0000".into()];
    assert_eq!(inspect(&machine).unwrap(), None);
}

#[test]
fn a_partial_installation_without_its_service_is_refused() {
    let mut machine = Fake::absent();
    machine.registered = true;
    assert!(refusal(&machine).contains("without its kernel service"));

    let mut machine = Fake::absent();
    machine.instances = vec!["0000".into()];
    machine.located = HashMap::from([(r"ROOT\PawnIO\0000".into(), (0, 7))]);
    assert!(refusal(&machine).contains("without its kernel service"));
}

#[test]
fn an_untrusted_catalog_is_refused_before_the_state_or_device_is_read() {
    let mut machine = Fake::installed();
    machine.trusted = false;
    let error = inspect(&machine).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(!machine.called("state"));
    assert!(!machine.called("binding 0000"));
}

#[test]
fn an_unexpected_service_configuration_is_refused() {
    for (service_type, start_type) in [(0x10, 3), (2, 3), (1, 2), (1, 4), (1, 0)] {
        let mut machine = Fake::installed();
        machine.pawnio().configuration.service_type = service_type;
        machine.pawnio().configuration.start_type = start_type;
        assert!(
            refusal(&machine).contains("demand-start kernel service"),
            "{service_type} {start_type}"
        );
        assert!(!machine.called(&format!(
            r"catalog {PACKAGE}\PawnIO.cat {PACKAGE}\PawnIO.sys"
        )));
    }
}

#[test]
fn the_driver_image_resolves_only_to_the_driver_store_package() {
    let driver = format!(r"{PACKAGE}\PawnIO.sys");
    for (image, resolved) in [
        (
            r"\SystemRoot\System32\DriverStore\FileRepository\pawnio.inf_amd64_0123abcd\PawnIO.sys",
            driver.as_str(),
        ),
        (
            r"%SystemRoot%\System32\DriverStore\FileRepository\pawnio.inf_amd64_0123abcd\PawnIO.sys",
            driver.as_str(),
        ),
        (
            r"\??\C:\Windows\System32\DriverStore\FileRepository\pawnio.inf_amd64_0123abcd\PawnIO.sys",
            driver.as_str(),
        ),
        (
            r"C:\WINDOWS\system32\DriverStore\FileRepository\PAWNIO.INF_AMD64_0123abcd\pawnio.SYS",
            r"C:\WINDOWS\system32\DriverStore\FileRepository\PAWNIO.INF_AMD64_0123abcd\pawnio.SYS",
        ),
    ] {
        assert_eq!(
            normalize_driver_path(image, WINDOWS).unwrap(),
            resolved,
            "{image}"
        );
    }
    for image in [
        // Relative to System32: allowed for other drivers, not PawnIO.
        r"System32\DriverStore\FileRepository\pawnio.inf_amd64_0123abcd\PawnIO.sys",
        r"\SystemRoot\\System32\DriverStore\FileRepository\pawnio.inf_amd64_0123abcd\PawnIO.sys",
        r"D:\Windows\System32\DriverStore\FileRepository\pawnio.inf_amd64_0123abcd\PawnIO.sys",
        r"C:\Windows\System32\drivers\PawnIO.sys",
        r"C:\Windows\System32\DriverStore\FileRepository\other.inf_amd64_0123abcd\PawnIO.sys",
        // Windows would open these as the package's driver; the kernel would
        // not load them as it.
        r"C:\Windows\System32\DriverStore\FileRepository\pawnio.inf_amd64_0123abcd.\PawnIO.sys",
        r"C:\Windows\System32\DriverStore.\FileRepository\pawnio.inf_amd64_0123abcd\PawnIO.sys",
        r"C:\Windows\System32\DriverStore\FileRepository\pawnio.inf_amd64_0123abcd\PawnIO.sys.",
        r"C:\Windows\System32\DriverStore\FileRepository\pawnio.inf_amd64_0123abcd\PawnIO.sys ",
        r"\?\C:\Windows\System32\DriverStore\FileRepository\pawnio.inf_amd64_0123abcd\PawnIO.sys",
        r"C:\Windows\System32\DriverStore\FileRepository\pawnio.inf_amd64_0123abcd\Other.sys",
        r"C:\Windows\System32\DriverStore\FileRepository\pawnio.inf_amd64_0123abcd\x\PawnIO.sys",
        r"C:\Windows\System32\DriverStore\FileRepository\x\pawnio.inf_amd64_0123abcd\PawnIO.sys",
        r"C:\Windows\System32\DriverStore\FileRepository\pawnio.inf_amd64_0123abcd\..\pawnio.inf_amd64_0123abcd\PawnIO.sys",
        r"C:/Windows/System32/DriverStore/FileRepository/pawnio.inf_amd64_0123abcd/PawnIO.sys",
        r"\\server\share\Windows\System32\DriverStore\FileRepository\pawnio.inf_amd64_0123abcd\PawnIO.sys",
        r"PawnIO.sys",
        "",
    ] {
        let error = normalize_driver_path(image, WINDOWS).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{image}");
    }
}

/// Managed `ValidateDriverPath` compares with `OrdinalIgnoreCase`: its
/// recorded case table joins í and Í but keeps ß, ı, ſ and the Kelvin sign
/// apart from SS, I, S and K.
#[test]
fn the_driver_path_compares_as_managed_ordinal_ignore_case() {
    let windows = "C:\\W\u{ed}ndows";
    let store = "C:\\W\u{cd}NDOWS\\System32\\DriverStore\\FileRepository";
    let driver = format!(r"{store}\pawnio.inf_amd64_0123abcd\PawnIO.sys");
    assert_eq!(normalize_driver_path(&driver, windows).unwrap(), driver);
    for (image, windows) in [
        (
            "C:\\W\u{131}ndows\\System32\\DriverStore\\FileRepository\\pawnio.inf_amd64_0123abcd\\PawnIO.sys",
            WINDOWS,
        ),
        (
            "C:\\STRASSE\\System32\\DriverStore\\FileRepository\\pawnio.inf_amd64_0123abcd\\PawnIO.sys",
            "C:\\Stra\u{df}e",
        ),
        (
            "C:\\Windows\\System32\\DriverStore\\FileRepository\\pawnio.inf_amd64_0123abcd\\PawnIO.\u{17f}y\u{17f}",
            WINDOWS,
        ),
        (
            "C:\\Windows\\System32\\DriverStore\\FileRepository\\pawn\u{131}o.inf_amd64_0123abcd\\PawnIO.sys",
            WINDOWS,
        ),
    ] {
        let error = normalize_driver_path(image, windows).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{image}");
    }
}

#[test]
fn an_unexpected_service_image_is_refused_before_the_catalog() {
    let mut machine = Fake::installed();
    machine.pawnio().configuration.image_path = r"C:\Windows\System32\drivers\PawnIO.sys".into();
    assert!(refusal(&machine).contains("Windows DriverStore"));
    assert!(
        machine
            .calls
            .borrow()
            .iter()
            .all(|call| !call.starts_with("catalog"))
    );
}

#[test]
fn the_device_must_be_one_present_bound_instance_with_a_status() {
    let mut machine = Fake::installed();
    machine.instances.push("0001".into());
    machine.located.insert(r"ROOT\PawnIO\0001".into(), (0, 8));
    assert!(refusal(&machine).contains("present: 2; registered: 2"));

    // A disconnected second registration is not counted.
    machine.located.remove(r"ROOT\PawnIO\0001");
    assert!(inspect(&machine).unwrap().is_some());

    // Only CR_NO_SUCH_DEVNODE proves absence.
    machine
        .located
        .insert(r"ROOT\PawnIO\0001".into(), (0x05, 0));
    assert!(refusal(&machine).contains("ConfigManager 5"));

    let mut machine = Fake::installed();
    machine.bindings.clear();
    assert!(refusal(&machine).contains("disappeared"));

    for binding in [
        Binding::default(),
        Binding {
            service: Some("PawnIO2".into()),
            hardware_ids: Some(vec![r"Root\PawnIO".into()]),
        },
        // An embedded NUL is part of the value, as .NET reads it.
        Binding {
            service: Some("PawnIO\0junk".into()),
            hardware_ids: Some(vec![r"Root\PawnIO".into()]),
        },
        Binding {
            service: Some("PawnIO".into()),
            hardware_ids: Some(vec![r"Root\Other".into()]),
        },
        Binding {
            service: Some("PawnIO".into()),
            hardware_ids: None,
        },
        // Managed `OrdinalIgnoreCase`: a dotless i is not I.
        Binding {
            service: Some("Pawn\u{131}O".into()),
            hardware_ids: Some(vec![r"Root\PawnIO".into()]),
        },
        Binding {
            service: Some("PawnIO".into()),
            hardware_ids: Some(vec!["Root\\Pawn\u{131}O".into()]),
        },
    ] {
        let mut machine = Fake::installed();
        machine.bindings.insert("0000".into(), binding.clone());
        assert!(refusal(&machine).contains("not bound"), "{binding:?}");
    }

    let mut machine = Fake::installed();
    machine.status = 0x1F;
    assert!(refusal(&machine).contains("ConfigManager 31"));
}

#[test]
fn a_stopped_service_left_without_device_or_registration_is_absent() {
    let mut machine = Fake::installed();
    machine.pawnio().state = 1;
    machine.registered = false;
    machine.instances.clear();
    assert_eq!(inspect(&machine).unwrap(), None);

    // A disconnected registration alone is still residue.
    machine.instances = vec!["0000".into()];
    machine.located.clear();
    assert_eq!(inspect(&machine).unwrap(), None);
}

#[test]
fn a_service_without_its_device_is_otherwise_refused() {
    let mut machine = Fake::installed();
    machine.instances.clear();
    assert!(refusal(&machine).contains("active without its Root\\PawnIO device (state 4)"));

    machine.pawnio().state = 1;
    assert!(refusal(&machine).contains("registered but its Root\\PawnIO device is missing"));
}

/// A launcher's admission inspects its machine afresh at every launch and
/// refuses with the inspection's reason; an admitted launch carries nothing.
#[test]
fn the_launch_admission_inspects_afresh_and_refuses_with_the_reason() {
    let machine = Fake::installed();
    let calls = machine.calls.clone();
    let admit = admission(machine);
    admit().unwrap();
    let inspected = calls.borrow().len();
    assert!(inspected > 0);
    admit().unwrap();
    assert_eq!(calls.borrow().len(), 2 * inspected);

    let absent = admission(Fake::absent());
    for _ in 0..2 {
        assert_eq!(
            absent().unwrap_err().to_string(),
            "PawnIO is not installed."
        );
    }
}
