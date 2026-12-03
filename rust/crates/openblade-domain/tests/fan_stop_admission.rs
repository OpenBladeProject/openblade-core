//! The guardian admission decisions against managed.
//!
//! `FanStopAdmissionNativeVectorsTests` (`OpenBlade.Service.Tests`) records
//! managed `WindowsHostIdentitySource`, `So6120WindowsSupervisedMetadata`,
//! `So6120SupervisedAdmission` and `So6120ServiceModelAdmission` over
//! scripted sources; each section replays here through the same scripts.
//! Managed builds its metadata capture and its per-command `Assess` inside
//! the live owner, so their stage and refusal order are pinned by the tests
//! after the vectors, against the managed source they cite. No test reads
//! the registry, SMBIOS, SCM, a session, power, a file or a device.
#![cfg(feature = "fan-stop")]

use openblade_domain::fan_stop::admission::capture::{
    self, CaptureFailure, ControllerSource, Controllers, Metadata, Reused, SessionSource,
    SmbiosSource, SmbiosUnavailable, Sources, Stage, Stamp,
};
use openblade_domain::fan_stop::admission::driver::{
    self, DRIVER_NAME, DRIVER_RELATIVE_PATH, DRIVER_TARGET, DriverContent, DriverMetadata,
    DriverSource, HeldDriver, INPOUT_DRIVER, PinRefusal, SERVICE_KERNEL_DRIVER, SERVICE_RUNNING,
    ServiceState,
};
use openblade_domain::fan_stop::admission::hid::{
    self, HidCandidate, HidIdentity, HidProbe, HidSource,
};
use openblade_domain::fan_stop::admission::host::{
    self, Architecture, Evidence, FailureDetail, HostKey, HostSource, PlatformEvidence,
};
use openblade_domain::fan_stop::admission::service::{
    self, ADMISSION_REFUSED, Assessment, FirmwareMetadata, FirmwareRefusal, Handoff, Owner,
};
use openblade_domain::fan_stop::admission::{SourceError, smbios};
use openblade_domain::fan_stop::contract::Contract;
use openblade_domain::fan_stop::journal::Identity;
use openblade_domain::fan_stop::reservation::OperationId;
use openblade_domain::fan_stop::sampler::SessionMetadata;
use serde_json::{Map, Value, json};
use std::cell::{Cell, RefCell};

const VECTORS: &str = include_str!(
    "../../../../tools/openblade-windows-host/tests/data/fan-stop-admission-vectors.json"
);
const SERVICE_PID: i32 = 42;
/// `DateTime.UnixEpoch.Ticks`.
const SERVICE_START: i64 = 621_355_968_000_000_000;
const SECOND: i64 = 10_000_000;

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

fn rows(section: &str) -> Vec<Value> {
    vectors()[section].as_array().unwrap().clone()
}

fn contract(index: &Value) -> &'static Contract {
    &Contract::ALL[usize::try_from(index.as_u64().unwrap()).unwrap()]
}

fn index_of(contract: &Contract) -> usize {
    Contract::ALL
        .iter()
        .position(|item| item == contract)
        .unwrap()
}

fn operation() -> OperationId {
    OperationId::parse("6f1c2b6e-1d2a-4c55-9a3e-0f3c5a7b9d10").unwrap()
}

fn controller_session() -> OperationId {
    OperationId::parse("0b7e4c1a-93d5-4f60-8c21-5e9a7d3f1b42").unwrap()
}

fn journal(contract: &Contract, service_pid: i32) -> Identity {
    Identity::for_service(
        &contract.evidence(),
        operation(),
        controller_session(),
        service_pid,
        SERVICE_START,
    )
}

// ------------------------------------------------------------------ host

/// The managed test's `ScriptedHost`: a row's platform and registry over
/// the identity of `identity`.
struct ScriptedHost<'a> {
    row: &'a Value,
    identity: &'static Contract,
    reads: RefCell<Vec<String>>,
}

impl<'a> ScriptedHost<'a> {
    fn new(row: &'a Value, identity: &'static Contract) -> Self {
        Self {
            row,
            identity,
            reads: RefCell::new(Vec::new()),
        }
    }
}

impl HostSource for ScriptedHost<'_> {
    fn platform(&self) -> Result<PlatformEvidence, SourceError> {
        let platform = &self.row["platform"];
        if let Some(code) = platform["throw"].as_i64() {
            return Err(SourceError {
                code: i32::try_from(code).unwrap(),
            });
        }
        let version: Vec<u32> =
            platform["version"]
                .as_array()
                .map_or(vec![10, 0, 26100, 0], |items| {
                    items
                        .iter()
                        .map(|item| u32::try_from(item.as_u64().unwrap()).unwrap())
                        .collect()
                });
        Ok(PlatformEvidence {
            is_windows: platform["isWindows"].as_bool().unwrap_or(true),
            is_workstation: platform["isWorkstation"].as_bool().unwrap_or(true),
            version: (version[0], version[1], version[2], version[3]),
            architecture: match platform["architecture"].as_str().unwrap_or("X64") {
                "X64" => Architecture::X64,
                "Arm64" => Architecture::Arm64,
                "X86" => Architecture::X86,
                "Arm" => Architecture::Arm,
                other => panic!("{other}"),
            },
        })
    }

    fn registry(&self, key: HostKey, value: &str) -> Result<Option<String>, SourceError> {
        let name = format!("{}/{value}", key.source());
        self.reads.borrow_mut().push(name.clone());
        let Some(scripted) = self.row["values"]
            .as_object()
            .and_then(|values| values.get(&name))
        else {
            return Ok(Some(
                match value {
                    "SystemManufacturer" => self.identity.manufacturer(),
                    "SystemProductName" => self.identity.product_name(),
                    "SystemSKU" => "RZ09-TEST",
                    "BIOSVersion" => "9.99",
                    other => panic!("{other}"),
                }
                .into(),
            ));
        };
        match scripted {
            Value::Null => Ok(None),
            Value::String(text) => Ok(Some(text.clone())),
            Value::Object(object) if object.contains_key("throw") => Err(SourceError {
                code: i32::try_from(object["throw"].as_i64().unwrap()).unwrap(),
            }),
            // A non-string value reads as no string.
            Value::Object(_) => Ok(None),
            other => panic!("{other}"),
        }
    }
}

fn host_json(read: &Result<Evidence, FailureDetail>) -> Value {
    match read {
        Ok(evidence) => json!({"evidence": {
            "manufacturer": evidence.manufacturer,
            "productName": evidence.product_name,
            "sku": evidence.sku,
            "biosVersion": evidence.bios_version,
        }}),
        Err(detail) => json!({"failure": {
            "reason": detail.reason.wire(),
            "source": detail.source,
            "field": detail.field,
            "expected": detail.expected,
            "actual": detail.actual,
            "hresult": detail.error.map(|error| error.code),
        }}),
    }
}

#[test]
fn host_identity_matches_managed() {
    let rows = rows("host");
    assert!(rows.len() >= 30);
    for row in &rows {
        let contract = contract(&row["contract"]);
        let source = ScriptedHost::new(row, contract);
        let read = host::read_exact_identity(&source, contract);
        assert_eq!(host_json(&read), row["result"], "{}", row["name"]);
        assert_eq!(
            read.is_ok(),
            read.as_ref()
                .is_ok_and(|evidence| evidence.matches(contract))
        );
    }
}

#[test]
fn current_host_matches_managed() {
    for row in rows("currentHost") {
        let source = ScriptedHost::new(&row, contract(&row["base"]));
        let selected = service::current_host_contract(&source).map(index_of);
        assert_eq!(json!(selected), row["selected"], "{}", row["name"]);
    }
}

#[test]
fn host_reads_both_sources_in_managed_order_and_sku_never_refuses() {
    let row = json!({"values": {"BIOS/SystemSKU": {"throw": -1}, "BIOS/BIOSVersion": null}});
    let source = ScriptedHost::new(&row, &Contract::ALL[0]);
    let evidence = host::read_exact_identity(&source, &Contract::ALL[0]).unwrap();
    assert_eq!((evidence.sku, evidence.bios_version), (None, None));
    assert_eq!(
        *source.reads.borrow(),
        [
            "BIOS/SystemManufacturer",
            "BIOS/SystemProductName",
            "BIOS/SystemSKU",
            "BIOS/BIOSVersion",
            "SystemInformation/SystemManufacturer",
            "SystemInformation/SystemProductName",
        ]
    );
    // A platform refusal reads no registry value.
    let row = json!({"platform": {"isWindows": false}});
    let source = ScriptedHost::new(&row, &Contract::ALL[0]);
    assert!(host::read_exact_identity(&source, &Contract::ALL[0]).is_err());
    assert!(source.reads.borrow().is_empty());
}

// ------------------------------------------------------------ constants

#[test]
fn constants_and_messages_match_managed() {
    let constants = &rows("constants")[0]["value"];
    for (index, contract) in Contract::ALL.iter().enumerate() {
        assert_eq!(constants["manufacturers"][index], contract.manufacturer());
        assert_eq!(constants["productNames"][index], contract.product_name());
        // Every contract is model-scoped: SKU and BIOS are diagnostic only.
        assert_eq!(constants["modelScoped"][index], true);
    }
    assert_eq!(constants["driverName"], DRIVER_NAME);
    assert_eq!(constants["driverRelativePath"], DRIVER_RELATIVE_PATH);
    assert_eq!(constants["driverTarget"], DRIVER_TARGET);
    assert_eq!(constants["driverBytes"], INPOUT_DRIVER.bytes);
    assert_eq!(constants["driverSha256"], INPOUT_DRIVER.sha256);
    assert_eq!(constants["kernelDriver"], SERVICE_KERNEL_DRIVER);
    assert_eq!(constants["running"], SERVICE_RUNNING);
    let names = |member: &str| -> Vec<(i64, String)> {
        constants[member]
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| (pair[0].as_i64().unwrap(), pair[1].as_str().unwrap().into()))
            .collect()
    };
    for (wire, name) in names("assessments") {
        let native = [
            Assessment::InputsMatched,
            Assessment::StaleMetadata,
            Assessment::HostMismatch,
            Assessment::EcVersionMismatch,
            Assessment::HidIdentityUnavailable,
            Assessment::SessionOrPowerMismatch,
            Assessment::DriverMismatch,
            Assessment::ControllerDetected,
            Assessment::OpenBladeHandoffMissingOrMismatched,
        ]
        .into_iter()
        .find(|assessment| format!("{assessment:?}") == name);
        match native {
            Some(assessment) => assert_eq!(i64::from(assessment.wire()), wire),
            None => assert_eq!(name, "CallerChallengeMissingOrMismatched"),
        }
    }
    let stages = [
        Stage::Platform,
        Stage::Host,
        Stage::Smbios,
        Stage::Hid,
        Stage::ConsoleAndPower,
        Stage::Driver,
        Stage::Controllers,
    ];
    let managed_stages = names("stages");
    assert_eq!(managed_stages.len(), stages.len());
    for (stage, (wire, name)) in stages.iter().zip(managed_stages) {
        assert_eq!(
            (i64::from(stage.wire()), stage.name()),
            (wire, name.as_str())
        );
    }
    let reasons = names("failureReasons");
    for (reason, name) in [
        (
            host::FailureReason::PlatformNotSupported,
            "PlatformNotSupported",
        ),
        (
            host::FailureReason::PlatformReadFailed,
            "PlatformReadFailed",
        ),
        (
            host::FailureReason::RegistryValueMissing,
            "RegistryValueMissing",
        ),
        (
            host::FailureReason::RegistryValueMismatch,
            "RegistryValueMismatch",
        ),
        (
            host::FailureReason::RegistryReadFailed,
            "RegistryReadFailed",
        ),
    ] {
        assert!(reasons.contains(&(i64::from(reason.wire()), name.into())));
    }

    assert_eq!(
        constants["pinMessages"],
        json!([
            PinRefusal::PathUnavailable.message(),
            PinRefusal::ContentDiffers.message()
        ])
    );
    let template = constants["smbiosUnavailable"][0].as_str().unwrap();
    for error in [Some(5), None] {
        let text = error.map(|code: i32| code.to_string()).unwrap_or_default();
        assert_eq!(
            FirmwareRefusal::SmbiosUnavailable(SmbiosUnavailable { error }).message(),
            template.replace("{error}", &text)
        );
    }
    assert_eq!(
        constants["firmwareMessages"],
        json!([
            FirmwareRefusal::HostMismatch.message(),
            FirmwareRefusal::NoFirmwareCandidate.message()
        ])
    );
    assert_eq!(
        constants["hostNotReviewed"],
        json!([FirmwareRefusal::HostNotReviewed.message()])
    );
    assert_eq!(
        constants["platformNotSupported"],
        FirmwareRefusal::PlatformNotSupported.message()
    );
    let owner = constants["ownerMessages"].as_array().unwrap();
    for stage in stages {
        let failure = CaptureFailure {
            stage,
            error: None,
            host: None,
        };
        assert_eq!(
            failure.message(),
            owner[0]
                .as_str()
                .unwrap()
                .replace("{read.FailedStage}", stage.name())
        );
    }
    assert_eq!(owner[1], ADMISSION_REFUSED);
}

// ------------------------------------------------------- smbios and hid

#[test]
fn smbios_matches_managed() {
    let rows = rows("smbios");
    assert!(rows.len() >= 18);
    for row in rows {
        let raw = hex(row["raw"].as_str().unwrap());
        let version = smbios::reported_ec_version(&raw).map(|(major, minor)| json!([major, minor]));
        assert_eq!(
            version.unwrap_or(Value::Null),
            row["version"],
            "{}",
            row["name"]
        );
    }
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

#[test]
fn smbios_size_bounds_the_read() {
    assert!(!smbios::table_size_admitted(0));
    assert!(!smbios::table_size_admitted(7));
    assert!(smbios::table_size_admitted(8));
    assert!(smbios::table_size_admitted(smbios::MAX_SMBIOS_BYTES));
    assert!(!smbios::table_size_admitted(smbios::MAX_SMBIOS_BYTES + 1));
    let oversized = vec![0; smbios::MAX_SMBIOS_BYTES + 1];
    assert_eq!(smbios::reported_ec_version(&oversized), None);
}

#[test]
fn hid_paths_and_targets_match_managed() {
    for row in rows("hidPaths") {
        let units: Vec<u16> = row["buffer"].as_str().unwrap().encode_utf16().collect();
        let paths = hid::parse_present_hid_paths(&units);
        assert_eq!(json!(paths), row["paths"], "{}", row["name"]);
    }
    for row in rows("hidTarget") {
        let target =
            hid::is_target_hid_path(contract(&row["contract"]), row["path"].as_str().unwrap());
        assert_eq!(json!(target), row["target"], "{}", row["name"]);
    }
    // A lone surrogate is refused natively, where managed keeps it.
    assert_eq!(hid::parse_present_hid_paths(&[0xD800, 0, 0]), None);
    assert!(!hid::list_size_admitted(0));
    assert!(hid::list_size_admitted(hid::MAX_HID_LIST_CHARACTERS));
    assert!(!hid::list_size_admitted(hid::MAX_HID_LIST_CHARACTERS + 1));
}

#[test]
fn the_control_collection_is_matched_on_five_fields_without_the_version() {
    // Managed `MatchesHid`. Admission also requires every candidate's vendor
    // and product, so only this direct check pins those two fields here.
    for contract in Contract::ALL {
        let control = hid::control_hid(contract);
        let versioned = hid::HidIdentity {
            version_number: 0x0200,
            ..control
        };
        assert!(control.is_control(contract) && versioned.is_control(contract));
        let others = [
            hid::HidIdentity {
                vendor_id: !control.vendor_id,
                ..control
            },
            hid::HidIdentity {
                product_id: !control.product_id,
                ..control
            },
            hid::HidIdentity {
                usage_page: 0x000C,
                ..control
            },
            hid::HidIdentity {
                usage: 1,
                ..control
            },
            hid::HidIdentity {
                feature_report_byte_length: 8,
                ..control
            },
        ];
        for other in others {
            assert!(!other.is_control(contract), "{other:?}");
        }
    }
}

// ------------------------------------------------------------------ driver

#[test]
fn driver_paths_match_managed() {
    for row in rows("paths") {
        let path = row["path"].as_str().unwrap();
        let expected = row["expected"].as_str().map_or_else(
            || driver::expected_driver_path(r"C:\Windows"),
            str::to_owned,
        );
        assert_eq!(
            json!([
                driver::is_path_fully_qualified(path),
                driver::expected_driver_path(path),
                driver::is_configured_driver_path(path, &expected)
            ]),
            json!([row["qualified"], row["combined"], row["configured"]]),
            "{}",
            row["name"]
        );
    }
}

fn admitted_driver() -> DriverMetadata {
    DriverMetadata {
        windows_directory: r"C:\Windows".into(),
        configured_path: r"\SystemRoot\System32\Drivers\inpoutx64.sys".into(),
        file_path: Some(r"C:\Windows\System32\Drivers\inpoutx64.sys".into()),
        service: ServiceState {
            service_type: SERVICE_KERNEL_DRIVER,
            status: SERVICE_RUNNING,
        },
        bytes: Some(INPOUT_DRIVER.bytes),
        sha256: Some(INPOUT_DRIVER.sha256.into()),
        dos_target: Some(DRIVER_TARGET.into()),
    }
}

fn driver_with(overrides: &Map<String, Value>) -> DriverMetadata {
    let mut metadata = admitted_driver();
    let text = |value: &Value| value.as_str().map(str::to_owned);
    for (name, value) in overrides {
        match name.as_str() {
            "windowsDirectory" => metadata.windows_directory = text(value).unwrap(),
            "configuredPath" => metadata.configured_path = text(value).unwrap(),
            "filePath" => metadata.file_path = text(value),
            "serviceType" => metadata.service.service_type = value.as_u64().unwrap() as u32,
            "serviceStatus" => metadata.service.status = value.as_u64().unwrap() as u32,
            "bytes" => metadata.bytes = value.as_u64(),
            "sha256" => metadata.sha256 = text(value),
            "dosTarget" => metadata.dos_target = text(value),
            other => panic!("{other}"),
        }
    }
    metadata
}

#[test]
fn driver_matches_managed() {
    let rows = rows("driver");
    assert!(rows.len() >= 24);
    for row in rows {
        let overrides = row["metadata"].as_object().cloned().unwrap_or_default();
        assert_eq!(
            json!(driver::matches_driver(&driver_with(&overrides))),
            row["matches"],
            "{}",
            row["name"]
        );
    }
}

// ------------------------------------------------------------------- model

fn path_for(contract: &Contract) -> String {
    format!(
        r"\\?\hid#vid_{:04x}&pid_{:04x}&mi_03&col01#fixture",
        contract.vendor_id(),
        contract.product_id()
    )
}

fn evidence(contract: &Contract) -> Evidence {
    Evidence {
        manufacturer: contract.manufacturer().into(),
        product_name: contract.product_name().into(),
        sku: Some("variant".into()),
        bios_version: Some("9.99".into()),
    }
}

fn session() -> SessionMetadata {
    SessionMetadata {
        interactive: false,
        process_session: 0,
        console_session: 1,
        ac_line_status: 1,
    }
}

/// The managed tests' admitted metadata, stamped at `now`.
fn metadata(contract: &Contract, now: i64) -> Metadata {
    Metadata {
        stamp: Stamp {
            run_id: operation(),
            console_session: 1,
            timestamp: now,
        },
        started: now,
        host: evidence(contract),
        reported_ec_version: Some(contract.ec_version()),
        hid: vec![HidCandidate {
            path: path_for(contract),
            identity: Some(hid::control_hid(contract)),
            open_error: None,
        }],
        session: session(),
        driver: admitted_driver(),
        controllers: Controllers {
            detected: Vec::new(),
            open_blade_status: Some(SERVICE_RUNNING),
            writer_pids: vec![SERVICE_PID],
        },
    }
}

fn model_metadata(contract: &'static Contract, overrides: &Value) -> Option<Metadata> {
    let mut metadata = metadata(contract, 0);
    if let Some(other) = overrides.get("hostContract") {
        metadata.host = evidence(self::contract(other));
    }
    if overrides.get("hostFailure").is_some() {
        // Capture refuses a failed host read; there is no metadata to assess.
        return None;
    }
    if let Some(version) = overrides.get("ec") {
        metadata.reported_ec_version = version.as_array().map(|pair| {
            (
                pair[0].as_u64().unwrap() as u16,
                pair[1].as_u64().unwrap() as u16,
            )
        });
    }
    if let Some(candidates) = overrides.get("hid").and_then(Value::as_array) {
        metadata.hid = candidates
            .iter()
            .map(|candidate| HidCandidate {
                path: candidate["path"]
                    .as_str()
                    .map_or_else(|| path_for(contract), str::to_owned),
                identity: candidate["identity"].as_array().map(|values| {
                    let value = |index: usize| values[index].as_u64().unwrap() as u16;
                    HidIdentity {
                        vendor_id: value(0),
                        product_id: value(1),
                        usage_page: value(2),
                        usage: value(3),
                        feature_report_byte_length: value(4),
                        // Rows carry a version so they prove it is ignored.
                        version_number: values.get(5).map_or(0, |_| value(5)),
                    }
                }),
                open_error: candidate["openError"].as_i64().map(|error| error as i32),
            })
            .collect();
    }
    Some(metadata)
}

#[test]
fn model_admission_matches_managed() {
    let rows = rows("model");
    assert!(rows.len() >= 25);
    for row in rows {
        let contract = contract(&row["contract"]);
        let journal_contract = row["journal"]
            .get("contract")
            .map_or(contract, self::contract);
        let service_pid = row["journal"]["servicePid"]
            .as_i64()
            .map_or(SERVICE_PID, |pid| pid as i32);
        let identity = journal(journal_contract, service_pid);
        let owner = Owner {
            contract,
            identity: &identity,
            service_pid: SERVICE_PID,
            service_start_utc_ticks: SERVICE_START,
        };
        let overrides = row.get("metadata").cloned().unwrap_or(json!({}));
        let assessment = match model_metadata(contract, &overrides) {
            Some(metadata) => service::assess_model(&owner, &metadata),
            // Managed's `HostIdentityReadResult` failure; natively the
            // capture fails at its Host stage before any assessment.
            None => Assessment::HostMismatch,
        };
        assert_eq!(
            json!(assessment.wire()),
            row["assessment"],
            "{}",
            row["name"]
        );
    }
}

// ---------------------------------------------------------------- firmware

/// An SMBIOS source answering a version as a minimal valid table, `None`
/// as a table without Type 0, or unavailable.
struct ScriptedSmbios {
    ec: Value,
    reads: Cell<usize>,
}

fn table(version: Option<(u8, u8)>) -> Vec<u8> {
    let mut structures = Vec::new();
    if let Some((major, minor)) = version {
        let mut type0 = vec![0u8; 0x18];
        type0[1] = 0x18;
        type0[0x16] = major;
        type0[0x17] = minor;
        structures.extend(type0);
        structures.extend([0, 0]);
    }
    structures.extend([0x7F, 4, 0, 0, 0, 0]);
    let mut raw = vec![0, 3, 4, 0];
    raw.extend(u32::try_from(structures.len()).unwrap().to_le_bytes());
    raw.extend(structures);
    raw
}

impl SmbiosSource for ScriptedSmbios {
    fn raw_table(&self) -> Result<Vec<u8>, SmbiosUnavailable> {
        self.reads.set(self.reads.get() + 1);
        match &self.ec {
            Value::Null => Ok(table(None)),
            Value::Array(pair) => Ok(table(Some((
                pair[0].as_u64().unwrap() as u8,
                pair[1].as_u64().unwrap() as u8,
            )))),
            _ => Err(SmbiosUnavailable { error: Some(5) }),
        }
    }
}

#[test]
fn firmware_selection_matches_managed() {
    for row in rows("firmware") {
        let family = contract(&row["family"]);
        let host_row = match row["host"].as_u64() {
            Some(_) => json!({}),
            None => json!({"platform": {"throw": -1}}),
        };
        let identity = row["host"]
            .as_u64()
            .map_or(family, |_| contract(&row["host"]));
        let host = ScriptedHost::new(&host_row, identity);
        let smbios = ScriptedSmbios {
            ec: row["ec"].clone(),
            reads: Cell::new(0),
        };
        let x64 = row["x64"].as_bool().unwrap_or(true);
        let result = service::capture_firmware(family, x64, &host, &smbios)
            .and_then(|metadata| service::select_firmware(family, &metadata));
        let observed = match result {
            Ok(selected) => {
                json!({"selected": index_of(selected), "versionRead": smbios.reads.get() == 1})
            }
            Err(refusal) => {
                let (exception, message) = match refusal {
                    FirmwareRefusal::PlatformNotSupported => {
                        ("PlatformNotSupportedException", Some(refusal.message()))
                    }
                    FirmwareRefusal::SmbiosUnavailable(_) => ("IOException", None),
                    FirmwareRefusal::HostMismatch | FirmwareRefusal::NoFirmwareCandidate => {
                        ("InvalidDataException", Some(refusal.message()))
                    }
                    FirmwareRefusal::HostNotReviewed => panic!("not a selection refusal"),
                };
                json!({"exception": exception, "message": message, "versionRead": smbios.reads.get() == 1})
            }
        };
        assert_eq!(observed, row["result"], "{}", row["name"]);
    }
}

#[test]
fn firmware_admission_names_the_family_then_its_firmware() {
    let host_row = json!({});
    let lamborghini = ScriptedHost::new(&host_row, &Contract::ALL[3]);
    let smbios = |ec| ScriptedSmbios {
        ec,
        reads: Cell::new(0),
    };
    let selected = service::admit_firmware(true, &lamborghini, &smbios(json!([1, 1]))).unwrap();
    assert_eq!(selected, &Contract::ALL[3]);
    let unknown = json!({"values": {
        "BIOS/SystemProductName": "Blade 16 - RZ09-0582",
        "SystemInformation/SystemProductName": "Blade 16 - RZ09-0582",
    }});
    let unknown = ScriptedHost::new(&unknown, &Contract::ALL[0]);
    let none = smbios(json!([1, 4]));
    assert_eq!(
        service::admit_firmware(true, &unknown, &none),
        Err(FirmwareRefusal::HostNotReviewed)
    );
    assert_eq!(none.reads.get(), 0);
    // A non-x64 process refuses before the SMBIOS read.
    let host = ScriptedHost::new(&host_row, &Contract::ALL[0]);
    let unread = smbios(json!([1, 4]));
    assert_eq!(
        service::admit_firmware(false, &host, &unread),
        Err(FirmwareRefusal::PlatformNotSupported)
    );
    assert_eq!(unread.reads.get(), 0);
    let metadata = FirmwareMetadata {
        process_x64: false,
        host: Ok(evidence(&Contract::ALL[0])),
        reported_ec_version: Some((1, 4)),
    };
    assert_eq!(
        service::select_firmware(&Contract::ALL[0], &metadata),
        Err(FirmwareRefusal::HostMismatch)
    );
}

#[test]
fn diagnostics_match_managed() {
    for row in rows("diagnostics") {
        assert_eq!(
            service::initial_refusal(
                row["stage"].as_str().unwrap(),
                row["detail"].as_str().unwrap()
            ),
            row["refusal"],
            "{}",
            row["name"]
        );
    }
}

// ------------------------------------------------------ per-command assess

struct ScriptedHandoff {
    delegated: bool,
    original: bool,
    asked: Vec<&'static str>,
}

impl ScriptedHandoff {
    fn new() -> Self {
        Self {
            delegated: true,
            original: true,
            asked: Vec::new(),
        }
    }
}

impl Handoff for ScriptedHandoff {
    fn ownership_still_delegated(&mut self) -> bool {
        self.asked.push("delegated");
        self.delegated
    }

    fn original_service_running(&mut self) -> bool {
        self.asked.push("original");
        self.original
    }
}

fn assess_at(
    now: i64,
    power_unresolved: bool,
    metadata: &Metadata,
    handoff: &mut ScriptedHandoff,
) -> Assessment {
    let identity = journal(&Contract::ALL[0], SERVICE_PID);
    let owner = Owner {
        contract: &Contract::ALL[0],
        identity: &identity,
        service_pid: SERVICE_PID,
        service_start_utc_ticks: SERVICE_START,
    };
    service::assess(&owner, now, power_unresolved, metadata, handoff)
}

/// `So6120ServiceDutyPlatform.Assess` (So6120ServiceDutyPlatform.cs:211-235).
#[test]
fn per_command_assessment_refuses_in_managed_order() {
    let now = 100 * SECOND;
    let admitted = metadata(&Contract::ALL[0], now - SECOND);
    let mut handoff = ScriptedHandoff::new();
    assert_eq!(
        assess_at(now, false, &admitted, &mut handoff),
        Assessment::InputsMatched
    );
    assert_eq!(handoff.asked, ["delegated", "original"]);

    // An unresolved power read refuses before anything else.
    let mut stale = admitted.clone();
    stale.started = -1;
    assert_eq!(
        assess_at(now, true, &stale, &mut ScriptedHandoff::new()),
        Assessment::SessionOrPowerMismatch
    );

    // Stale: another run, a negative or reversed start, a future stamp, or
    // older than five seconds.
    let stale_cases: [fn(&mut Metadata); 4] = [
        |m| m.stamp.run_id = OperationId::EMPTY,
        |m| m.started = -1,
        |m| m.started = m.stamp.timestamp + 1,
        |m| m.stamp.timestamp = 101 * SECOND,
    ];
    for edit in stale_cases {
        let mut metadata = admitted.clone();
        edit(&mut metadata);
        metadata.host = evidence(&Contract::ALL[1]);
        assert_eq!(
            assess_at(now, false, &metadata, &mut ScriptedHandoff::new()),
            Assessment::StaleMetadata
        );
    }
    // A negative start refuses even within the age bound.
    let mut early = metadata(&Contract::ALL[0], 0);
    early.started = -1;
    assert_eq!(
        assess_at(0, false, &early, &mut ScriptedHandoff::new()),
        Assessment::StaleMetadata
    );
    let mut boundary = admitted.clone();
    boundary.started = now - service::MAXIMUM_METADATA_AGE;
    assert_eq!(
        assess_at(now, false, &boundary, &mut ScriptedHandoff::new()),
        Assessment::InputsMatched
    );
    boundary.started -= 1;
    assert_eq!(
        assess_at(now, false, &boundary, &mut ScriptedHandoff::new()),
        Assessment::StaleMetadata
    );

    // Model before session, session before driver, driver before
    // controllers, controllers before the handoff.
    let mut model = admitted.clone();
    model.reported_ec_version = None;
    model.session.interactive = true;
    assert_eq!(
        assess_at(now, false, &model, &mut ScriptedHandoff::new()),
        Assessment::EcVersionMismatch
    );
    for edit in [
        (|m: &mut Metadata| m.session.interactive = true) as fn(&mut Metadata),
        |m| m.session.process_session = 1,
    ] {
        let mut metadata = admitted.clone();
        edit(&mut metadata);
        metadata.driver.bytes = None;
        assert_eq!(
            assess_at(now, false, &metadata, &mut ScriptedHandoff::new()),
            Assessment::SessionOrPowerMismatch
        );
    }
    let mut driver = admitted.clone();
    driver.driver.sha256 = None;
    driver.controllers.detected.push("RazerAppEngine".into());
    assert_eq!(
        assess_at(now, false, &driver, &mut ScriptedHandoff::new()),
        Assessment::DriverMismatch
    );
    let mut controllers = admitted.clone();
    controllers
        .controllers
        .detected
        .push("RazerAppEngine".into());
    let mut handoff = ScriptedHandoff::new();
    handoff.delegated = false;
    assert_eq!(
        assess_at(now, false, &controllers, &mut handoff),
        Assessment::ControllerDetected
    );
    assert!(handoff.asked.is_empty());
}

/// The handoff: still delegated, no other OpenBlade writer, and the
/// original service (or a stopped service with no writer).
#[test]
fn per_command_handoff_matches_managed() {
    let now = 100 * SECOND;
    let admitted = metadata(&Contract::ALL[0], now);
    let handoff_refused = Assessment::OpenBladeHandoffMissingOrMismatched;

    let mut handoff = ScriptedHandoff::new();
    handoff.delegated = false;
    assert_eq!(
        assess_at(now, false, &admitted, &mut handoff),
        handoff_refused
    );
    assert_eq!(handoff.asked, ["delegated"]);

    let mut other = admitted.clone();
    other.controllers.writer_pids = vec![SERVICE_PID, 7];
    let mut handoff = ScriptedHandoff::new();
    assert_eq!(assess_at(now, false, &other, &mut handoff), handoff_refused);
    assert_eq!(handoff.asked, ["delegated"]);
    // One writer that is not the original refuses before the original is
    // asked about.
    other.controllers.writer_pids = vec![7];
    let mut handoff = ScriptedHandoff::new();
    assert_eq!(assess_at(now, false, &other, &mut handoff), handoff_refused);
    assert_eq!(handoff.asked, ["delegated"]);

    let mut handoff = ScriptedHandoff::new();
    handoff.original = false;
    assert_eq!(
        assess_at(now, false, &admitted, &mut handoff),
        handoff_refused
    );

    let mut duplicate = admitted.clone();
    duplicate.controllers.writer_pids = vec![SERVICE_PID, SERVICE_PID];
    let mut handoff = ScriptedHandoff::new();
    assert_eq!(
        assess_at(now, false, &duplicate, &mut handoff),
        handoff_refused
    );
    assert_eq!(handoff.asked, ["delegated"]);

    // Caller loss: no writer, the service stopped or stopping.
    for (status, expected) in [
        (Some(1), Assessment::InputsMatched),
        (Some(3), Assessment::InputsMatched),
        (Some(SERVICE_RUNNING), handoff_refused),
        (None, handoff_refused),
    ] {
        let mut lost = admitted.clone();
        lost.controllers.writer_pids.clear();
        lost.controllers.open_blade_status = status;
        let mut handoff = ScriptedHandoff::new();
        handoff.original = false;
        assert_eq!(
            assess_at(now, false, &lost, &mut handoff),
            expected,
            "{status:?}"
        );
        assert_eq!(handoff.asked, ["delegated"]);
    }
}

/// `Acquire`'s command-free refusals (So6120ServiceDutyPlatform.cs:106-123).
#[test]
fn acquire_refusals_match_managed() {
    let admitted = metadata(&Contract::ALL[0], 0);
    assert_eq!(service::acquire_refusal(&admitted, SERVICE_PID), None);
    for console in [0, u32::MAX] {
        let mut metadata = admitted.clone();
        metadata.session.console_session = console;
        metadata.stamp.console_session = console;
        metadata.controllers.open_blade_status = None;
        assert_eq!(
            service::acquire_refusal(&metadata, SERVICE_PID).unwrap(),
            format!(
                "Initial command-free Stop admission refused (stage=ActiveConsoleSession; consoleSession={console}; boundSession={console})."
            )
        );
    }
    for (status, text) in [
        (None, ""),
        (Some(1), "Stopped"),
        (Some(3), "StopPending"),
        (Some(9), "9"),
    ] {
        let mut metadata = admitted.clone();
        metadata.controllers.open_blade_status = status;
        metadata.controllers.writer_pids.clear();
        assert_eq!(
            service::acquire_refusal(&metadata, SERVICE_PID).unwrap(),
            format!(
                "Initial command-free Stop admission refused (stage=ServiceRunning; serviceStatus={text})."
            )
        );
    }
    for (writers, count, present) in [
        (vec![], 0, "False"),
        (vec![7], 1, "False"),
        (vec![SERVICE_PID, 7], 2, "True"),
    ] {
        let mut metadata = admitted.clone();
        metadata.controllers.writer_pids = writers;
        assert_eq!(
            service::acquire_refusal(&metadata, SERVICE_PID).unwrap(),
            format!(
                "Initial command-free Stop admission refused (stage=ServiceWriterOwnership; writerCount={count}; originalWriterPresent={present})."
            )
        );
    }
}

// ------------------------------------------------------------------ capture

#[derive(Default)]
struct Scripted {
    log: RefCell<Vec<&'static str>>,
    fail: Option<Stage>,
    smbios: Option<Vec<u8>>,
    hid_paths: Vec<String>,
    driver_missing_file: bool,
    driver_image: Option<String>,
    driver_reparse: bool,
}

impl Scripted {
    fn admitted() -> Self {
        Self {
            smbios: Some(table(Some((1, 4)))),
            hid_paths: vec![
                path_for(&Contract::ALL[1]),
                path_for(&Contract::ALL[0]),
                format!("{}2", path_for(&Contract::ALL[0])),
            ],
            driver_image: Some(r"\SystemRoot\System32\drivers\inpoutx64.sys".into()),
            ..Self::default()
        }
    }

    fn step(&self, name: &'static str, stage: Stage) -> Result<(), SourceError> {
        self.log.borrow_mut().push(name);
        if self.fail == Some(stage) {
            Err(SourceError::win32(5))
        } else {
            Ok(())
        }
    }
}

impl HostSource for Scripted {
    fn platform(&self) -> Result<PlatformEvidence, SourceError> {
        self.step("platform", Stage::Host)?;
        Ok(PlatformEvidence {
            is_windows: true,
            is_workstation: true,
            version: (10, 0, 26100, 0),
            architecture: Architecture::X64,
        })
    }

    fn registry(&self, _: HostKey, value: &str) -> Result<Option<String>, SourceError> {
        Ok(Some(
            match value {
                "SystemManufacturer" => "Razer",
                "SystemProductName" => "Blade 16 - RZ09-0581",
                _ => "diagnostic",
            }
            .into(),
        ))
    }
}

impl SmbiosSource for Scripted {
    fn raw_table(&self) -> Result<Vec<u8>, SmbiosUnavailable> {
        self.log.borrow_mut().push("smbios");
        match (&self.smbios, self.fail) {
            (_, Some(Stage::Smbios)) | (None, _) => Err(SmbiosUnavailable { error: Some(87) }),
            (Some(raw), _) => Ok(raw.clone()),
        }
    }
}

impl HidSource for Scripted {
    fn present_paths(&self) -> Result<Vec<String>, SourceError> {
        self.step("hid", Stage::Hid)?;
        Ok(self.hid_paths.clone())
    }

    fn probe(&self, path: &str) -> Result<HidProbe, SourceError> {
        self.log.borrow_mut().push("probe");
        Ok(if path.ends_with('2') {
            HidProbe::OpenFailed(5)
        } else {
            HidProbe::Identity(hid::control_hid(&Contract::ALL[0]))
        })
    }
}

impl SessionSource for Scripted {
    fn session(&self) -> Result<SessionMetadata, SourceError> {
        self.step("session", Stage::ConsoleAndPower)?;
        Ok(session())
    }
}

impl DriverSource for Scripted {
    fn windows_directory(&self) -> Result<String, SourceError> {
        self.step("windows", Stage::Driver)?;
        Ok(r"C:\Windows".into())
    }

    fn configured_image_path(&self) -> Result<Option<String>, SourceError> {
        self.log.borrow_mut().push("image");
        Ok(self.driver_image.clone())
    }

    fn service(&self) -> Result<ServiceState, SourceError> {
        self.log.borrow_mut().push("scm");
        Ok(ServiceState {
            service_type: SERVICE_KERNEL_DRIVER,
            status: SERVICE_RUNNING,
        })
    }

    fn is_reparse_point(&self, path: &str) -> Result<bool, SourceError> {
        self.log.borrow_mut().push("attributes");
        assert_eq!(path, r"C:\Windows\System32\Drivers\inpoutx64.sys");
        if self.driver_missing_file {
            Err(SourceError::win32(2))
        } else {
            Ok(self.driver_reparse)
        }
    }

    fn content(&self, _: &str) -> Result<DriverContent, SourceError> {
        self.log.borrow_mut().push("hash");
        Ok(DriverContent {
            bytes: INPOUT_DRIVER.bytes,
            sha256: Some(INPOUT_DRIVER.sha256.into()),
        })
    }

    fn dos_target(&self) -> Option<String> {
        self.log.borrow_mut().push("dos");
        Some(DRIVER_TARGET.into())
    }
}

impl ControllerSource for Scripted {
    fn controllers(&self) -> Result<Controllers, SourceError> {
        self.step("controllers", Stage::Controllers)?;
        Ok(Controllers {
            detected: Vec::new(),
            open_blade_status: Some(SERVICE_RUNNING),
            writer_pids: vec![SERVICE_PID],
        })
    }
}

struct Pin {
    held: bool,
    path: &'static str,
    bytes: u64,
}

impl HeldDriver for Pin {
    fn is_held(&self) -> bool {
        self.held
    }
    fn path(&self) -> &str {
        self.path
    }
    fn bytes(&self) -> Result<u64, SourceError> {
        Ok(self.bytes)
    }
}

fn capture_with(
    scripted: &Scripted,
    windows: bool,
    x64: bool,
    reused: Option<Reused<'_>>,
) -> Result<Metadata, CaptureFailure> {
    let tick = Cell::new(10);
    let clock = || {
        tick.set(tick.get() + 1);
        tick.get()
    };
    let sources = Sources {
        windows,
        process_x64: x64,
        clock: &clock,
        host: scripted,
        smbios: scripted,
        hid: scripted,
        session: scripted,
        driver: scripted,
        controllers: scripted,
    };
    capture::capture(operation(), &Contract::ALL[0], &sources, reused)
}

#[test]
fn capture_reads_every_stage_in_managed_order() {
    let scripted = Scripted::admitted();
    let metadata = capture_with(&scripted, true, true, None).unwrap();
    assert_eq!(
        *scripted.log.borrow(),
        [
            "platform",
            "smbios",
            "hid",
            "probe",
            "probe",
            "session",
            "windows",
            "image",
            "scm",
            "attributes",
            "hash",
            "dos",
            "controllers"
        ]
    );
    assert_eq!((metadata.started, metadata.stamp.timestamp), (11, 12));
    assert_eq!(metadata.stamp.run_id, operation());
    assert_eq!(metadata.stamp.console_session, 1);
    assert_eq!(metadata.reported_ec_version, Some((1, 4)));
    // Only target paths are probed; the unopenable one stays a candidate.
    assert_eq!(metadata.hid.len(), 2);
    assert_eq!(metadata.hid[1].open_error, Some(5));
    assert_eq!(metadata.driver, admitted_driver_with_image());
    let identity = journal(&Contract::ALL[0], SERVICE_PID);
    let owner = Owner {
        contract: &Contract::ALL[0],
        identity: &identity,
        service_pid: SERVICE_PID,
        service_start_utc_ticks: SERVICE_START,
    };
    // The unopenable sibling makes the HID inspection incomplete.
    assert_eq!(
        service::assess_model(&owner, &metadata),
        Assessment::HidIdentityUnavailable
    );
}

fn admitted_driver_with_image() -> DriverMetadata {
    DriverMetadata {
        configured_path: r"\SystemRoot\System32\drivers\inpoutx64.sys".into(),
        ..admitted_driver()
    }
}

#[test]
fn capture_names_the_first_failed_stage() {
    for (windows, x64) in [(false, true), (true, false)] {
        let scripted = Scripted::admitted();
        let failure = capture_with(&scripted, windows, x64, None).unwrap_err();
        assert_eq!((failure.stage, failure.error), (Stage::Platform, None));
        assert!(scripted.log.borrow().is_empty());
    }
    for stage in [
        Stage::Host,
        Stage::Smbios,
        Stage::Hid,
        Stage::ConsoleAndPower,
        Stage::Driver,
        Stage::Controllers,
    ] {
        let scripted = Scripted {
            fail: Some(stage),
            ..Scripted::admitted()
        };
        let failure = capture_with(&scripted, true, true, None).unwrap_err();
        assert_eq!(failure.stage, stage, "{stage:?}");
        let expected = match stage {
            Stage::Host => None,
            Stage::Smbios => Some(87),
            _ => Some(SourceError::win32(5).code),
        };
        assert_eq!(failure.error, expected, "{stage:?}");
        assert_eq!(failure.host.is_some(), stage == Stage::Host);
        let last = *scripted.log.borrow().last().unwrap();
        assert_eq!(
            last,
            match stage {
                Stage::Host => "platform",
                Stage::Smbios => "smbios",
                Stage::Hid => "hid",
                Stage::ConsoleAndPower => "session",
                Stage::Driver => "windows",
                _ => "controllers",
            }
        );
    }
    // A missing driver file fails the Driver stage, as GetAttributes throws.
    let scripted = Scripted {
        driver_missing_file: true,
        ..Scripted::admitted()
    };
    let failure = capture_with(&scripted, true, true, None).unwrap_err();
    assert_eq!(failure.stage, Stage::Driver);
    assert_eq!(failure.error, Some(SourceError::win32(2).code));
    // A malformed SMBIOS table is an absent version, not a failure.
    let scripted = Scripted {
        smbios: Some(vec![0; 8]),
        ..Scripted::admitted()
    };
    assert_eq!(
        capture_with(&scripted, true, true, None)
            .unwrap()
            .reported_ec_version,
        None
    );
}

#[test]
fn a_pinned_owner_reuses_only_the_boot_table_and_the_pinned_digest() {
    let pin = Pin {
        held: true,
        path: r"c:\windows\system32\drivers\INPOUTX64.SYS",
        bytes: INPOUT_DRIVER.bytes,
    };
    let reused = Reused {
        pin: &pin,
        boot_ec_version: (1, 4),
    };
    let scripted = Scripted {
        smbios: None,
        ..Scripted::admitted()
    };
    let metadata = capture_with(&scripted, true, true, Some(reused)).unwrap();
    assert_eq!(
        *scripted.log.borrow(),
        [
            "platform",
            "hid",
            "probe",
            "probe",
            "session",
            "windows",
            "image",
            "scm",
            "attributes",
            "dos",
            "controllers"
        ]
    );
    assert_eq!(metadata.reported_ec_version, Some((1, 4)));
    assert_eq!(
        metadata.driver.sha256.as_deref(),
        Some(INPOUT_DRIVER.sha256)
    );
    assert!(Stage::Platform.fresh_per_submission() && Stage::Driver.fresh_per_submission());
    assert!(!Stage::Smbios.fresh_per_submission());

    // A pin of another length carries no digest.
    let short = Pin {
        bytes: INPOUT_DRIVER.bytes - 1,
        ..pin
    };
    let metadata = capture_with(
        &Scripted::admitted(),
        true,
        true,
        Some(Reused {
            pin: &short,
            boot_ec_version: (1, 4),
        }),
    )
    .unwrap();
    assert_eq!(
        (metadata.driver.bytes, metadata.driver.sha256),
        (Some(INPOUT_DRIVER.bytes - 1), None)
    );
    // A released pin or a pin of another path fails the Driver stage.
    for broken in [
        Pin { held: false, ..pin },
        Pin {
            path: r"C:\Windows\System32\Drivers\inpout32.sys",
            ..pin
        },
    ] {
        let failure = capture_with(
            &Scripted::admitted(),
            true,
            true,
            Some(Reused {
                pin: &broken,
                boot_ec_version: (1, 4),
            }),
        )
        .unwrap_err();
        assert_eq!(
            (failure.stage, failure.error),
            (Stage::Driver, Some(SourceError::IO.code))
        );
    }
}

#[test]
fn an_unconfigured_or_reparse_driver_is_measured_no_further() {
    for scripted in [
        Scripted {
            driver_image: Some(r"\??\C:\Windows\System32\Drivers\inpoutx64.sys".into()),
            ..Scripted::admitted()
        },
        Scripted {
            driver_image: None,
            ..Scripted::admitted()
        },
        Scripted {
            driver_reparse: true,
            ..Scripted::admitted()
        },
    ] {
        let metadata = capture_with(&scripted, true, true, None).unwrap();
        let log = scripted.log.borrow();
        assert!(!log.contains(&"hash") && !log.contains(&"dos"));
        assert_eq!(metadata.driver.file_path, None);
        assert!(!driver::matches_driver(&metadata.driver));
    }
}

/// A Driver stage source with a given Windows directory and measurement.
struct DriverOnly {
    windows: &'static str,
    content: DriverContent,
}

impl DriverSource for DriverOnly {
    fn windows_directory(&self) -> Result<String, SourceError> {
        Ok(self.windows.into())
    }

    fn configured_image_path(&self) -> Result<Option<String>, SourceError> {
        Ok(Some(r"\SystemRoot\System32\drivers\inpoutx64.sys".into()))
    }

    fn service(&self) -> Result<ServiceState, SourceError> {
        Ok(ServiceState {
            service_type: SERVICE_KERNEL_DRIVER,
            status: SERVICE_RUNNING,
        })
    }

    fn is_reparse_point(&self, _: &str) -> Result<bool, SourceError> {
        Ok(false)
    }

    fn content(&self, _: &str) -> Result<DriverContent, SourceError> {
        Ok(self.content.clone())
    }

    fn dos_target(&self) -> Option<String> {
        Some(DRIVER_TARGET.into())
    }
}

#[test]
fn driver_metadata_needs_a_qualified_windows_directory_and_a_reviewed_length_digest() {
    let reviewed = DriverContent {
        bytes: INPOUT_DRIVER.bytes,
        sha256: Some(INPOUT_DRIVER.sha256.into()),
    };
    let metadata = driver::read_metadata(
        &DriverOnly {
            windows: r"C:\Windows",
            content: reviewed.clone(),
        },
        None,
    )
    .unwrap();
    assert!(driver::matches_driver(&metadata));
    // Managed's ReadDriverMetadata throws IOException before any read.
    for windows in ["Windows", "", r"\Windows"] {
        let source = DriverOnly {
            windows,
            content: reviewed.clone(),
        };
        assert_eq!(
            driver::read_metadata(&source, None),
            Err(SourceError::IO),
            "{windows}"
        );
    }
    // A digest reported beside another length is not kept.
    let other_length = DriverOnly {
        windows: r"C:\Windows",
        content: DriverContent {
            bytes: 100,
            sha256: Some(INPOUT_DRIVER.sha256.into()),
        },
    };
    let metadata = driver::read_metadata(&other_length, None).unwrap();
    assert_eq!((metadata.bytes, metadata.sha256), (Some(100), None));
}

// ---------------------------------------------------------------- pin rules

#[test]
fn pin_path_and_content_rules() {
    let expected = r"C:\Windows\System32\Drivers\inpoutx64.sys";
    assert_eq!(
        driver::pin_path(r"C:\Windows", Some(expected)).as_deref(),
        Ok(expected)
    );
    assert_eq!(
        driver::pin_path(r"C:\Windows\", Some(&expected.to_ascii_lowercase())).as_deref(),
        Ok(expected)
    );
    for (windows, file) in [
        (r"C:\Windows", None),
        (
            r"C:\Windows",
            Some(r"C:\Windows\System32\Drivers\inpout32.sys"),
        ),
        (r"D:\Windows", Some(expected)),
        ("Windows", Some(r"Windows\System32\Drivers\inpoutx64.sys")),
        ("", Some(DRIVER_RELATIVE_PATH)),
    ] {
        assert_eq!(
            driver::pin_path(windows, file),
            Err(PinRefusal::PathUnavailable),
            "{windows} {file:?}"
        );
    }

    let content = b"fixture driver bytes";
    let digest = driver::sha256_hex(content);
    assert_eq!(digest.len(), 64);
    assert!(
        digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte.is_ascii_uppercase())
    );
    let review = driver::DriverReview {
        bytes: content.len() as u64,
        sha256: Box::leak(digest.into_boxed_str()),
    };
    assert_eq!(driver::pin_content(&review, review.bytes, content), Ok(()));
    // The reported length, the bytes read and the digest must all agree.
    assert_eq!(
        driver::pin_content(&review, review.bytes + 1, content),
        Err(PinRefusal::ContentDiffers)
    );
    assert_eq!(
        driver::pin_content(&review, review.bytes, &content[1..]),
        Err(PinRefusal::ContentDiffers)
    );
    // A short read never passes, even when its digest is the review's.
    let short = driver::DriverReview {
        bytes: review.bytes + 1,
        sha256: review.sha256,
    };
    assert_eq!(
        driver::pin_content(&short, short.bytes, content),
        Err(PinRefusal::ContentDiffers)
    );
    let mut altered = *content;
    altered[0] ^= 1;
    assert_eq!(
        driver::pin_content(&review, review.bytes, &altered),
        Err(PinRefusal::ContentDiffers)
    );
    assert_eq!(
        driver::pin_content(&INPOUT_DRIVER, INPOUT_DRIVER.bytes, &[0; 15008]),
        Err(PinRefusal::ContentDiffers)
    );
    assert_eq!(
        driver::sha256_hex(b""),
        "E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855"
    );
}
