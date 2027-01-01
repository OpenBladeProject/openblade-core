//! The layout of PawnIO setups before 2.1.0, against managed
//! `ResolveLegacyDriverPath`, `InspectLegacy` and their tests.
use super::super::{
    Configuration, Installation, inspect,
    legacy::{self, driver_path},
    verify_available,
};
use super::{Fake, WINDOWS, refusal};
use std::{collections::HashMap, io};

const PROGRAM_FILES: &str = r"C:\Program Files";
const DRIVER: &str = r"C:\Program Files\PawnIO\PawnIO.sys";
const IDENTITY: &str = "sha256:pawnio-driver";
/// The image of the issue #1089 reporter's log.
const REPORTED: &str = r"\??\C:\Program Files\PawnIO\PawnIO.sys";
const DEMAND_START: &str = "PawnIO is not the expected demand-start kernel service.";

fn configuration(service_type: u32, start_type: u32, image_path: &str) -> Configuration {
    Configuration {
        service_type,
        start_type,
        image_path: image_path.into(),
    }
}

/// A trusted, running PawnIO of the older layout: no device, and no
/// DriverStore package a catalog could verify.
fn legacy() -> Fake {
    let mut machine = Fake::installed();
    machine.pawnio().configuration = configuration(1, 2, REPORTED);
    machine.instances.clear();
    machine.located.clear();
    machine.bindings.clear();
    machine.trusted = false;
    machine.embedded = Some(IDENTITY.into());
    machine
}

/// The managed members themselves, recorded by
/// `LegacyPawnIoNativeVectorsTests`: which configuration is the older
/// layout, and what refuses it for a device or a missing file.
#[test]
fn the_older_layout_replays_the_recorded_managed_answers() {
    let vectors: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/data/legacy-pawnio-vectors.json"
    ))
    .unwrap();
    let rows = |section: &str| {
        let rows = vectors[section].as_array().unwrap();
        assert!(!rows.is_empty(), "{section}");
        rows
    };
    let error = |row: &serde_json::Value| row["error"].as_str().map(str::to_owned);

    for row in rows("paths") {
        let value = |name: &str| u32::try_from(row[name].as_u64().unwrap()).unwrap();
        let text = |name: &str| row[name].as_str().unwrap();
        let resolved = driver_path(
            &configuration(
                value("service_type"),
                value("start_type"),
                text("image_path"),
            ),
            text("windows"),
            text("program_files"),
        );
        assert_eq!(
            resolved.map_err(|error| error.to_string()),
            match error(row) {
                Some(message) => Err(message),
                None => Ok(row["driver"].as_str().map(str::to_owned)),
            },
            "{row}"
        );
    }

    for row in rows("bindings") {
        let mut machine = legacy();
        machine.instances = serde_json::from_value(row["instances"].clone()).unwrap();
        machine.located = row["located"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(id, result)| {
                let result = u32::try_from(result.as_u64().unwrap()).unwrap();
                (id.clone(), (result, 1))
            })
            .collect();
        assert_eq!(
            inspect(&machine).err().map(|error| error.to_string()),
            error(row),
            "{row}"
        );
        let calls = machine.calls.borrow();
        let queried: Vec<&str> = calls
            .iter()
            .filter_map(|call| call.strip_prefix("locate "))
            .collect();
        assert_eq!(serde_json::json!(queried), row["queried"], "{row}");
    }

    for row in rows("missing") {
        let mut machine = legacy();
        machine.driver_exists = false;
        let service = machine.pawnio().clone();
        let refused = legacy::inspect(&machine, &service, row["driver"].as_str().unwrap());
        assert_eq!(
            refused.err().map(|error| error.to_string()),
            error(row),
            "{row}"
        );
    }
}

#[test]
fn an_auto_start_service_in_the_vendor_directory_is_the_older_layout() {
    for image in [
        REPORTED,
        r"\??\c:\program files\pawnio\pawnio.sys",
        r"\DosDevices\C:\Program Files\PawnIO\PawnIO.sys",
        DRIVER,
    ] {
        assert_eq!(
            driver_path(&configuration(1, 2, image), WINDOWS, PROGRAM_FILES).unwrap(),
            Some(DRIVER.into()),
            "{image}"
        );
    }
}

/// Any other type, start mode or path keeps the checks of the current
/// layout, with their messages.
#[test]
fn any_other_configuration_keeps_the_current_checks_and_messages() {
    const STORE: &str =
        r"\SystemRoot\System32\DriverStore\FileRepository\pawnio.inf_amd64_0123abcd\PawnIO.sys";
    const UNSTORED: &str = "PawnIO must bind the signed package in the Windows DriverStore.";
    for (service_type, start_type, image, message) in [
        (1, 3, REPORTED, UNSTORED),
        (1, 4, REPORTED, DEMAND_START),
        (1, 1, REPORTED, DEMAND_START),
        (16, 2, REPORTED, DEMAND_START),
        (2, 2, REPORTED, DEMAND_START),
        (1, 2, STORE, DEMAND_START),
        (
            1,
            2,
            r"\??\C:\Program Files (x86)\PawnIO\PawnIO.sys",
            DEMAND_START,
        ),
        (1, 2, r"\??\C:\Program Files\Other\PawnIO.sys", DEMAND_START),
        (1, 2, r"\??\C:\Program Files\PawnIO\Other.sys", DEMAND_START),
        (
            1,
            2,
            r"\??\C:\Program Files\PawnIO\nested\..\PawnIO.sys",
            DEMAND_START,
        ),
        (1, 2, r"C:/Program Files/PawnIO/PawnIO.sys", DEMAND_START),
        // The whole path must match: a longer name is another file, and so,
        // to the kernel, is one Windows would trim.
        (
            1,
            2,
            r"\??\C:\Program Files\PawnIO\PawnIO.sys.bak",
            DEMAND_START,
        ),
        (
            1,
            2,
            r"\??\C:\Program Files\PawnIO\PawnIO.sys.x",
            DEMAND_START,
        ),
        (
            1,
            2,
            r"\??\C:\Program Files\PawnIO\PawnIO.sys.",
            DEMAND_START,
        ),
        (
            1,
            2,
            r"\??\C:\Program Files\PawnIO\PawnIO.sys ",
            DEMAND_START,
        ),
        // Device prefixes the resolver does not strip.
        (1, 2, r"\?\C:\Program Files\PawnIO\PawnIO.sys", DEMAND_START),
        (
            1,
            2,
            r"/??/C:/Program Files/PawnIO/PawnIO.sys",
            DEMAND_START,
        ),
        (
            1,
            2,
            r"\??\D:\Program Files\PawnIO\PawnIO.sys",
            DEMAND_START,
        ),
        (1, 2, r"\??\C:\Users\User\PawnIO\PawnIO.sys", DEMAND_START),
        // Managed `OrdinalIgnoreCase`: a dotless i is not I.
        (
            1,
            2,
            "\\??\\C:\\Program F\u{131}les\\PawnIO\\PawnIO.sys",
            DEMAND_START,
        ),
        // An unresolvable path is read only for an auto-start kernel
        // service.
        (1, 4, r"PawnIO\PawnIO.sys", DEMAND_START),
        (16, 2, r"PawnIO\PawnIO.sys", DEMAND_START),
    ] {
        let mut machine = legacy();
        machine.pawnio().configuration = configuration(service_type, start_type, image);
        assert_eq!(
            driver_path(&machine.pawnio().configuration, WINDOWS, PROGRAM_FILES).unwrap(),
            None,
            "{service_type} {start_type} {image}"
        );
        assert_eq!(
            refusal(&machine),
            message,
            "{service_type} {start_type} {image}"
        );
        assert!(!machine.called(&format!("embedded {DRIVER}")));
        assert!(!machine.called("state"));
    }
}

#[test]
fn an_auto_start_image_that_does_not_resolve_is_refused_for_its_path() {
    for (image, message) in [
        (
            r"PawnIO\PawnIO.sys",
            "The driver image path is not absolute or a supported Windows alias.",
        ),
        (
            r"System32\drivers\PawnIO.sys",
            "The driver image path is not absolute or a supported Windows alias.",
        ),
        (
            r#""C:\Program Files\PawnIO\PawnIO.sys""#,
            "The driver image path is not absolute or a supported Windows alias.",
        ),
        (
            r"\SystemRoot\\PawnIO.sys",
            "The driver image has an ambiguous SystemRoot path.",
        ),
    ] {
        let mut machine = legacy();
        machine.pawnio().configuration.image_path = image.into();
        let error = inspect(&machine).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{image}");
        assert_eq!(error.to_string(), message, "{image}");
    }
}

/// Without Program Files nothing is the older layout, as managed reads the
/// folder as empty.
#[test]
fn the_older_layout_needs_a_resolved_program_files() {
    assert_eq!(
        driver_path(&configuration(1, 2, r"\PawnIO\PawnIO.sys"), WINDOWS, "")
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        driver_path(&configuration(1, 2, r"C:\PawnIO\PawnIO.sys"), WINDOWS, "").unwrap(),
        None
    );
    let mut machine = legacy();
    machine.program_files = None;
    assert_eq!(refusal(&machine), DEMAND_START);
}

/// It is admitted by its own embedded signature alone, in managed's order,
/// with no catalog, device binding or uninstall registration read.
#[test]
fn a_trusted_running_older_service_is_admitted_without_a_package_or_device() {
    for registered in [true, false] {
        let mut machine = legacy();
        machine.registered = registered;
        assert_eq!(
            verify_available(&machine).unwrap(),
            Installation {
                started: true,
                content_identity: IDENTITY.into(),
            }
        );
        assert_eq!(
            *machine.calls.borrow(),
            [
                "configuration".into(),
                format!("exists {DRIVER}"),
                format!("embedded {DRIVER}"),
                "state".into(),
            ]
        );
    }
}

/// A stopped older service is installed and not started, with or without
/// its uninstall registration: never absent, as the current layout's
/// uninstall residue is.
#[test]
fn a_stopped_older_service_is_not_started_and_never_absent() {
    for state in [1, 2, 3, 7] {
        for registered in [true, false] {
            let mut machine = legacy();
            machine.pawnio().state = state;
            machine.registered = registered;
            assert_eq!(
                inspect(&machine).unwrap(),
                Some(Installation {
                    started: false,
                    content_identity: IDENTITY.into(),
                })
            );
            assert_eq!(
                verify_available(&machine).unwrap_err().to_string(),
                "The trusted PawnIO device is not started; a restart may be required."
            );
        }
    }
}

/// An unreadable device list does not prove that no device is present, and
/// an unreadable status does not prove that the service runs or stopped.
#[test]
fn an_unreadable_device_list_or_status_is_refused() {
    let mut machine = legacy();
    machine.instances_unreadable = true;
    assert_eq!(refusal(&machine), "The device list is unavailable.");
    assert!(!machine.called("state"));

    let mut machine = legacy();
    machine.pawnio().state_unreadable = true;
    assert_eq!(refusal(&machine), "The service status is unavailable.");
}

#[test]
fn a_missing_older_driver_file_explains_the_repair() {
    let mut machine = legacy();
    machine.driver_exists = false;
    let error = inspect(&machine).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        error.to_string(),
        r"The PawnIO service is registered, but its driver file is missing: C:\Program Files\PawnIO\PawnIO.sys. Uninstall or reinstall PawnIO, then run setup again."
    );
    assert!(!machine.called(&format!("embedded {DRIVER}")));
}

#[test]
fn an_untrusted_older_driver_is_refused_before_the_device_or_state_is_read() {
    let mut machine = legacy();
    machine.embedded = None;
    machine.instances = vec!["0000".into()];
    assert_eq!(refusal(&machine), "The driver is not signed by Microsoft.");
    assert!(!machine.called(r"locate ROOT\PawnIO\0000"));
    assert!(!machine.called("state"));
}

/// A disconnected device registration is ignored. A present device means
/// two installations, and an unreadable one does not prove absence.
#[test]
fn a_present_or_unknown_device_beside_the_older_service_is_refused() {
    let mut machine = legacy();
    machine.instances = vec!["0000".into(), "0001".into()];
    assert!(verify_available(&machine).is_ok());
    assert!(machine.called(r"locate ROOT\PawnIO\0001"));

    for present in [1, 2] {
        let mut machine = legacy();
        machine.instances = vec!["0000".into(), "0001".into()];
        machine.located = HashMap::from([
            (r"ROOT\PawnIO\0001".into(), (0, 8)),
            (
                r"ROOT\PawnIO\0000".into(),
                (if present == 2 { 0 } else { 0x0D }, 7),
            ),
        ]);
        let error = inspect(&machine).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            error.to_string(),
            format!(
                "PawnIO has both an older service and a Root\\PawnIO device (present: {present}). Uninstall PawnIO, restart Windows, then run setup again."
            )
        );
        assert!(!machine.called("state"));
    }

    let mut machine = legacy();
    machine.instances = vec!["0000".into()];
    machine.located = HashMap::from([(r"ROOT\PawnIO\0000".into(), (0x33, 0))]);
    assert_eq!(
        refusal(&machine),
        "PawnIO device presence is unavailable (ConfigManager 51)."
    );
}
