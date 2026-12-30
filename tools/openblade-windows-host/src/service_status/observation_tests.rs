//! The observation members against managed's recorded values.
use super::observation::*;
use super::*;
use serde_json::json;

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../tests/data/status-observation-vectors.json"
    ))
    .unwrap()
}

fn status(access: i32) -> Snapshot {
    Snapshot::observed_read_only(0, access, false, false, vec![], None, String::new())
}

fn wire(status: &Snapshot) -> Value {
    serde_json::to_value(status).unwrap()
}

#[test]
fn firmware_compatibility_is_managed_s_for_the_exact_model_and_no_claim_elsewhere() {
    let recorded = vectors();
    let rows = recorded["firmware"].as_array().unwrap();
    assert!(rows.len() >= 10);
    for row in rows {
        let bios = row["bios"].as_str();
        let compatibility = firmware_compatibility(Some("RZ09-0581"), bios);
        assert_eq!(json!(compatibility), row["compatibility"], "{row}");
        let published = wire(
            &status(0).with_host_presentation(&HostPresentation::new(String::new(), compatibility)),
        );
        assert_eq!(published["firmwareCompatibility"], row["compatibility"]);
        for other in [
            Some("RZ09-0528"),
            Some("rz09-0581"),
            Some("RZ09-05810"),
            None,
        ] {
            assert_eq!(firmware_compatibility(other, bios), 0, "{other:?} {row}");
        }
    }
}

#[cfg(feature = "service-thermal-mutation-v1")]
#[test]
fn unconfirmed_writes_are_ascending_distinct_subsystems() {
    for (set, expected) in [
        (0, json!([])),
        (subsystem::PERFORMANCE, json!([0])),
        (subsystem::FANS, json!([1])),
        (subsystem::BATTERY, json!([2])),
        (subsystem::LIGHTING, json!([3])),
        (subsystem::JOURNALED, json!([0, 1, 2])),
        (subsystem::LIGHTING | subsystem::PERFORMANCE, json!([0, 3])),
    ] {
        let published = wire(&status(0).with_unconfirmed_writes(set));
        assert_eq!(published["unconfirmedWrites"], expected);
    }
}

/// Every observation row managed recorded, from the facts that row's step
/// established: the reason and AC presence, for the active client and for
/// another session.
#[cfg(feature = "service-mailbox-observation-v1")]
#[test]
fn the_reason_and_ac_presence_are_managed_s() {
    let recorded = vectors();
    let mut rows = 0;
    for sequence in recorded["sequences"].as_array().unwrap() {
        for step in sequence["steps"].as_array().unwrap() {
            let transient = step["observationReason"]
                .as_u64()
                .filter(|reason| matches!(reason, 1 | 2))
                .map(|reason| u8::try_from(reason).unwrap());
            for (access, member) in [
                (0, "externalPowerPresent"),
                (1, "inactiveExternalPowerPresent"),
            ] {
                let mut base = status(access).with_external_power_presence(true);
                base.device_verified = step["deviceVerified"] == true;
                // The class is still retained under a transient reason.
                if step["observationReason"] == 3 || transient.is_some() {
                    base.power_class = PowerClass::Retained;
                }
                base.active_power_source = 0;
                let published = wire(&base.with_observation(transient));
                assert_eq!(published["observationReason"], step["observationReason"]);
                assert_eq!(published["externalPowerPresent"], step[member], "{step}");
            }
            rows += 1;
        }
    }
    assert!(rows >= 19);
}

/// Only a verified device's known class is retained, and only a verified
/// device is in transient doubt.
#[cfg(feature = "service-mailbox-observation-v1")]
#[test]
fn an_unverified_device_and_an_unknown_source_give_no_reason() {
    for (verified, source, transient, expected) in [
        (true, 0, None, 3),
        (true, 2, None, 3),
        (true, 3, None, 0),
        (true, 1, None, 0),
        (false, 0, None, 0),
        (true, 3, Some(1), 1),
        (false, 3, Some(1), 0),
        (false, 0, Some(2), 0),
    ] {
        let mut base = status(0);
        base.device_verified = verified;
        base.active_power_source = source;
        base.power_class = PowerClass::Retained;
        assert_eq!(
            wire(&base.with_observation(transient))["observationReason"],
            expected,
            "{verified} {source} {transient:?}"
        );
    }
}

#[cfg(feature = "service-mailbox-observation-v1")]
#[test]
fn ac_presence_needs_windows_ac_and_the_active_client() {
    let verified = |present: bool| {
        let mut base = status(0).with_external_power_presence(present);
        base.device_verified = true;
        base.with_observation(None)
    };
    assert_eq!(wire(&verified(true))["externalPowerPresent"], true);
    assert_eq!(wire(&verified(false))["externalPowerPresent"], false);
    // A copy made for another caller withholds it.
    #[cfg(feature = "service-thermal-mutation-v1")]
    for copy in [
        verified(true).redact_private(),
        verified(true).inactive_mutation(),
    ] {
        assert_eq!(wire(&copy)["externalPowerPresent"], false);
    }
}

/// Why the saved fan curve does not run leads the message of the curve's own
/// user and takes the place of a completed read. Another caller's copy keeps
/// the read alone, and a rebase carries the note with the private message.
#[cfg(feature = "service-fan-curve-v1")]
#[test]
fn a_curve_that_does_not_run_leads_its_user_s_message() {
    let note = || Some("The curve stopped.".to_owned());
    let mut read = status(0);
    read.set_public_message(THERMAL_READ);
    // Without a private message there is no user to tell.
    assert_eq!(read.clone().with_curve_note(note()).message, THERMAL_READ);
    let mut own = read.clone();
    own.set_private_message("Saved fan intent.");
    let told = own.clone().with_curve_note(note());
    assert_eq!(told.message, "The curve stopped. Saved fan intent.");
    assert_eq!(told.redact_private().message, read.redact_private().message);
    assert_eq!(told.rebase_thermal_mutation(&read).message, told.message);
    assert_eq!(told.with_curve_note(None).message, own.message);
    // Any other public message stays.
    own.set_public_message("Thermal settings read. HyperBoost is on.");
    assert_eq!(
        own.with_curve_note(note()).message,
        "The curve stopped. HyperBoost is on. Saved fan intent."
    );
}

/// The one version the build embeds: `Directory.Build.props`', with the
/// channel and revision a bound build names.
#[test]
fn the_service_version_is_the_product_version() {
    let props = include_str!("../../../../Directory.Build.props");
    let version = product_version::defined(props).unwrap();
    let revision = option_env!("OPENBLADE_NATIVE_SOURCE").unwrap_or_default();
    let named = option_env!("OPENBLADE_NATIVE_VERSION").unwrap_or_default();
    assert_eq!(
        wire(&status(0))["serviceVersion"],
        product_version::stated(version, named, revision).unwrap()
    );
    assert_ne!(version, env!("CARGO_PKG_VERSION"));

    let element = |body: &str| format!("<P><OpenBladeVersion>{body}</OpenBladeVersion></P>");
    assert_eq!(
        product_version::defined(&element("1.2.3-nightly.4")),
        Some("1.2.3-nightly.4")
    );
    for refused in [
        String::new(),
        "<P><OpenBladeVersion>1.2.3</P>".into(),
        element(""),
        element("1.2.3 "),
        element("$(Version)"),
        element(&"1".repeat(33)),
        element("1.2.3") + &element("1.2.4"),
    ] {
        assert_eq!(product_version::defined(&refused), None, "{refused}");
    }
}

/// This image holds the whole version in a section of its own, however the
/// code that sends it is compiled. build.rs gives every role the same one.
/// Only an optimized image loses a static without `#[used]`, so the generated
/// source is checked for it; the role build checks the finished images.
#[test]
fn the_image_holds_its_version_in_one_piece() {
    let source = include_str!(concat!(env!("OUT_DIR"), "/service_identity.rs"));
    for section in [".obid", ".obver"] {
        let kept = format!("#[used]\n#[unsafe(link_section = \"{section}\")]\nstatic ");
        assert_eq!(source.matches(&kept).count(), 1, "{section}");
    }
    let image = std::fs::read(std::env::current_exe().unwrap()).unwrap();
    let header = image[..4096]
        .windows(8)
        .position(|name| name == b".obver\0\0")
        .unwrap();
    let word =
        |at: usize| u32::from_le_bytes(image[header + at..][..4].try_into().unwrap()) as usize;
    let (size, start) = (word(8), word(20));
    assert_eq!(
        &image[start..][..size],
        env!("OPENBLADE_PRODUCT_VERSION").as_bytes()
    );
}

/// Each package channel's version is embedded as it is named, and a bound
/// build that names none, or another build's, fails.
#[test]
fn a_bound_build_states_the_version_of_its_channel() {
    let revision = "0123456789abcdef0123456789abcdef01234567";
    let stated = |named: &str| product_version::stated("1.2.3", named, revision);
    for named in [
        "1.2.3+01234567",
        "1.2.3-nightly.1+01234567",
        "1.2.3-nightly.65535+01234567",
    ] {
        assert_eq!(stated(named).as_deref(), Ok(named));
    }
    for refused in [
        "",
        "1.2.3",
        " 1.2.3+01234567",
        "1.2.3+01234567 ",
        "1.2.30+01234567",
        "1.2.4+01234567",
        "1.2+01234567",
        "1.2.3+",
        "1.2.3+0123456",
        "1.2.3+012345678",
        "1.2.3+0123456789abcdef0123456789abcdef01234567",
        "1.2.3+89abcdef",
        "1.2.3+01234567+01234567",
        "1.2.3-nightly.4",
        "1.2.3-nightly.4+89abcdef",
        "1.2.3-nightly.+01234567",
        "1.2.3-nightly.0+01234567",
        "1.2.3-nightly.04+01234567",
        "1.2.3-nightly.+4+01234567",
        "1.2.3-nightly.65536+01234567",
        "1.2.3-nightly.4.5+01234567",
        "1.2.3-Nightly.4+01234567",
        "1.2.3-stable.4+01234567",
        "1.2.4-nightly.4+01234567",
        "65535.1.2.3+01234567",
    ] {
        assert!(stated(refused).is_err(), "{refused}");
    }

    assert_eq!(
        product_version::stated("1.2.3", "", "").as_deref(),
        Ok("1.2.3")
    );
    assert!(product_version::stated("1.2.3", "1.2.3", "").is_err());

    // The longest version a package can have still passes the status check.
    let longest = "65535.65535.65535-nightly.65535+01234567";
    let mut status = status(0);
    status.service_version =
        product_version::stated("65535.65535.65535", longest, revision).unwrap();
    status.verify(0).unwrap();
}

#[path = "../product_version.rs"]
mod product_version;
