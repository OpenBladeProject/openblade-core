//! The managed vectors for the guardian process frames and owner status.
//!
//! `FanStopGuardianShellNativeVectorsTests` builds each status with
//! `Program.cs`'s own expression and records its JSON, decodes each Service
//! command as `RunOwnerAsync`'s reader does and records the owner identity
//! frame. Here the same rows replay through `fan_stop::guardian`. The lease
//! and owner-result rows replay in the host's guardian process shell.
#![cfg(feature = "fan-stop")]
use openblade_domain::fan_stop::EndReason;
use openblade_domain::fan_stop::guardian::{
    self, Command, MAXIMUM_FRAME_BYTES, OwnerIdentity, Phase, Refusal, Snapshot, status,
};
use openblade_domain::fan_stop::reservation::OperationId;
use serde_json::Value;

const VECTORS: &str = include_str!(
    "../../../../tools/openblade-windows-host/tests/data/fan-stop-guardian-shell-vectors.json"
);
const OPERATION: &str = "6f1c2b6e-1d2a-4c55-9a3e-0f3c5a7b9d10";

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

fn rows<'a>(vectors: &'a Value, section: &str) -> &'a [Value] {
    vectors[section].as_array().unwrap()
}

fn end_reason(value: &Value) -> EndReason {
    match value.as_i64().unwrap_or(0) {
        0 => EndReason::None,
        1 => EndReason::ThermalThreshold,
        2 => EndReason::SafetyCondition,
        3 => EndReason::PowerChanged,
        4 => EndReason::SessionChanged,
        5 => EndReason::CallerRequest,
        other => panic!("end reason {other}"),
    }
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

/// The row's status through the builder for its kind, as the managed test
/// builds it with `Program.cs`'s expression.
pub fn snapshot(row: &Value) -> Snapshot {
    let operation = OperationId::parse(row["operation"].as_str().unwrap_or(OPERATION)).unwrap();
    let revision = row["revision"].as_i64().unwrap_or(1);
    let stop_confirmed = row["stopConfirmed"].as_bool().unwrap_or(false);
    let end = end_reason(&row["endReason"]);
    let reason = text(&row["reason"]);
    let built = match row["kind"].as_str().unwrap() {
        "starting" => status::starting(operation, revision),
        "stopped" => {
            assert!(stop_confirmed, "a held owner's Stop is always confirmed");
            status::stopped(
                operation,
                revision,
                i32::try_from(row["power"].as_i64().unwrap()).unwrap(),
            )
        }
        "returning" => status::returning(
            operation,
            revision,
            stop_confirmed,
            row["stoppedObserved"].as_bool().unwrap(),
            end,
            reason.unwrap(),
        ),
        "completed" => status::completed(operation, revision, stop_confirmed, end, reason),
        "refused" => {
            assert!(!stop_confirmed, "a refusal never follows a confirmed Stop");
            status::refused(operation, revision, end, reason.unwrap())
        }
        "recovery" => status::recovery(
            operation,
            revision,
            stop_confirmed,
            end,
            reason,
            text(&row["failure"]).unwrap(),
        ),
        "startupRefused" => status::startup_refused(operation, row["error"].as_str().unwrap()),
        kind => panic!("unknown kind {kind}"),
    };
    Snapshot {
        owner_exited: row["ownerExited"].as_bool().unwrap_or(false),
        ..built
    }
}

#[test]
fn statuses_encode_managed_bytes() {
    let vectors = vectors();
    for row in rows(&vectors, "snapshots") {
        let encoded = String::from_utf8(snapshot(row).encode()).unwrap();
        assert_eq!(encoded, row["json"].as_str().unwrap(), "{}", row["name"]);
    }
}

#[test]
fn service_commands_feed_the_managed_signal_byte() {
    let vectors = vectors();
    let operation = OperationId::parse(OPERATION).unwrap();
    for row in rows(&vectors, "commands") {
        let payload = row["text"].as_str().unwrap().as_bytes();
        let expected = row["byte"].as_u64().map(|byte| u8::try_from(byte).unwrap());
        assert_eq!(
            guardian::service_signal(payload, operation),
            expected,
            "{}",
            row["name"]
        );
    }
}

#[test]
fn the_owner_identity_encodes_managed_bytes() {
    let vectors = vectors();
    for row in rows(&vectors, "identity") {
        let identity = OwnerIdentity {
            pid: i32::try_from(row["pid"].as_i64().unwrap()).unwrap(),
            start_utc_ticks: row["startUtcTicks"].as_i64().unwrap(),
        };
        assert_eq!(
            String::from_utf8(identity.encode()).unwrap(),
            row["json"].as_str().unwrap()
        );
    }
}

#[test]
fn released_requires_the_observed_exit_and_a_clean_terminal() {
    let operation = OperationId::parse(OPERATION).unwrap();
    let completed = status::completed(operation, 5, true, EndReason::CallerRequest, None);
    assert!(
        !completed.released(),
        "the owner cannot attest its own exit"
    );
    let exited = Snapshot {
        owner_exited: true,
        ..completed.clone()
    };
    assert!(exited.released());
    let refused = Snapshot {
        owner_exited: true,
        ..status::refused(operation, 2, EndReason::None, "x".into())
    };
    assert!(refused.released());
    for broken in [
        Snapshot {
            failure: Some("x".into()),
            ..exited.clone()
        },
        Snapshot {
            command_pending: true,
            ..exited.clone()
        },
        Snapshot {
            phase: Phase::RecoveryRequired,
            ..exited.clone()
        },
        Snapshot {
            stop_confirmed: true,
            ..refused
        },
    ] {
        assert!(!broken.released(), "{broken:?}");
    }
    assert!(completed.terminal());
    assert!(!status::starting(operation, 1).terminal());
}

#[test]
fn frames_carry_managed_bounds() {
    // FanStopGuardianTransport.cs 36-56: a little-endian length, then 1 to
    // 8192 payload bytes.
    assert_eq!(guardian::frame(b"{}").unwrap(), [2, 0, 0, 0, b'{', b'}']);
    assert_eq!(guardian::frame(b""), None);
    assert_eq!(guardian::frame(&vec![b' '; MAXIMUM_FRAME_BYTES + 1]), None);
    assert_eq!(
        guardian::frame(&vec![b' '; MAXIMUM_FRAME_BYTES])
            .unwrap()
            .len(),
        MAXIMUM_FRAME_BYTES + 4
    );
    assert_eq!(guardian::frame_length(8192i32.to_le_bytes()), Some(8192));
    assert_eq!(guardian::frame_length(1i32.to_le_bytes()), Some(1));
    for refused in [0, -1, 8193, i32::MIN, i32::MAX] {
        assert_eq!(guardian::frame_length(refused.to_le_bytes()), None);
    }
}

#[test]
fn commands_keep_their_wire_values() {
    let command = Command::decode(
        br#"{"OperationId":"6f1c2b6e-1d2a-4c55-9a3e-0f3c5a7b9d10","Kind":2,"ObservedPowerSource":7}"#,
    )
    .unwrap();
    assert_eq!(command.kind, guardian::command_kind::AUTOMATIC);
    assert_eq!(command.observed_power, Some(7));
    assert!(command.continue_stop);
}

#[test]
fn texts_truncate_to_managed_units() {
    let long = "a".repeat(1100);
    assert_eq!(guardian::truncated(&long).len(), 1024);
    // A pair the cut would split is dropped whole.
    let split = format!("{}\u{1F600}", "a".repeat(1023));
    assert_eq!(guardian::truncated(&split), "a".repeat(1023));
    assert_eq!(guardian::truncated("short"), "short");
}

#[test]
fn compact_operations_parse_like_managed_n_format() {
    let id = OperationId::parse(OPERATION).unwrap();
    assert_eq!(
        OperationId::parse_compact("6F1C2B6E1D2A4C559A3E0F3C5A7B9D10"),
        Some(id)
    );
    assert_eq!(OperationId::parse_compact(&id.compact()), Some(id));
    for refused in [
        OPERATION,
        "6f1c2b6e1d2a4c559a3e0f3c5a7b9d1",
        "6f1c2b6e1d2a4c559a3e0f3c5a7b9d1g",
        "+f1c2b6e1d2a4c559a3e0f3c5a7b9d10",
        "",
    ] {
        assert_eq!(OperationId::parse_compact(refused), None, "{refused}");
    }
}

/// Every status the owner publishes decodes back to itself on the Service,
/// except one that claims its owner's exit, which only the Service attests.
#[test]
fn published_statuses_decode_as_the_service_reads_them() {
    let vectors = vectors();
    for row in rows(&vectors, "snapshots") {
        let built = snapshot(row);
        let json = row["json"].as_str().unwrap().as_bytes();
        let decoded = Snapshot::decode(json);
        if built.owner_exited {
            assert_eq!(decoded, Err(Refusal::Invalid), "{}", row["name"]);
        } else {
            assert_eq!(decoded.as_ref(), Ok(&built), "{}", row["name"]);
            assert_eq!(decoded.unwrap().encode(), json, "{}", row["name"]);
        }
    }
}

/// `WindowsFanStopGuardianClient.RunAsync` 166-170: each status row's text
/// read as a frame, accepted as managed re-encodes it or refused with the
/// exception managed throws.
#[test]
fn status_frames_decode_as_managed_reads_them() {
    let vectors = vectors();
    for row in rows(&vectors, "statuses") {
        let decoded = Snapshot::decode(row["text"].as_str().unwrap().as_bytes());
        match (row["status"].as_str(), row["error"].as_str()) {
            (Some(status), None) => {
                let decoded = decoded.unwrap_or_else(|error| panic!("{}: {error:?}", row["name"]));
                assert_eq!(
                    String::from_utf8(decoded.encode()).unwrap(),
                    status,
                    "{}",
                    row["name"]
                );
            }
            (None, Some(error)) => assert_eq!(
                decoded.map_err(Refusal::exception),
                Err(error),
                "{}",
                row["name"]
            ),
            _ => panic!("{} records one outcome", row["name"]),
        }
    }
}

/// `PumpAsync` 232-234: each beat row's command, through the beat
/// constructor and the encoder, and back through the owner's reader.
#[test]
fn service_beats_encode_managed_bytes() {
    let vectors = vectors();
    let operation = OperationId::parse(OPERATION).unwrap();
    for row in rows(&vectors, "beats") {
        let automatic = row["kind"].as_i64() == Some(2);
        assert_eq!(row["continueStop"].as_bool(), Some(!automatic));
        let power = row["power"]
            .as_i64()
            .map(|power| i32::try_from(power).unwrap());
        let command = Command::beat(operation, automatic, power);
        let encoded = command.encode();
        assert_eq!(
            std::str::from_utf8(&encoded).unwrap(),
            row["json"].as_str().unwrap(),
            "{}",
            row["name"]
        );
        assert_eq!(Command::decode(&encoded), Ok(command), "{}", row["name"]);
        assert_eq!(
            guardian::service_signal(&encoded, operation),
            Some(if automatic { 2 } else { 1 }),
            "{}",
            row["name"]
        );
    }
}

/// `RunAsync` 155: the proxy's identity frame, accepted or refused as
/// managed reads it.
#[test]
fn identity_frames_decode_as_managed_reads_them() {
    let vectors = vectors();
    for row in rows(&vectors, "identityReads") {
        let decoded = OwnerIdentity::decode(row["text"].as_str().unwrap().as_bytes());
        match (row["identity"].as_object(), row["error"].as_str()) {
            (Some(identity), None) => assert_eq!(
                decoded,
                Ok(OwnerIdentity {
                    pid: i32::try_from(identity["pid"].as_i64().unwrap()).unwrap(),
                    start_utc_ticks: identity["startUtcTicks"].as_i64().unwrap(),
                }),
                "{}",
                row["name"]
            ),
            (None, Some(error)) => assert_eq!(
                decoded.map_err(Refusal::exception),
                Err(error),
                "{}",
                row["name"]
            ),
            _ => panic!("{} records one outcome", row["name"]),
        }
    }
    for row in rows(&vectors, "identity") {
        let json = row["json"].as_str().unwrap().as_bytes();
        assert_eq!(
            OwnerIdentity::decode(json).map(|identity| identity.encode()),
            Ok(json.to_vec())
        );
    }
}

/// A status payload has the frame's bounds before it is read.
#[test]
fn status_payloads_keep_the_frame_bounds() {
    let operation = OperationId::parse(OPERATION).unwrap();
    let status = status::starting(operation, 1);
    let mut padded = status.encode();
    padded.resize(MAXIMUM_FRAME_BYTES, b' ');
    assert_eq!(Snapshot::decode(&padded), Ok(status));
    padded.push(b' ');
    assert_eq!(Snapshot::decode(&padded), Err(Refusal::Invalid));
    assert_eq!(Snapshot::decode(b""), Err(Refusal::Invalid));
    assert_eq!(OwnerIdentity::decode(b""), Err(Refusal::Invalid));
    assert_eq!(Refusal::Malformed.exception(), "JsonException");
    assert_eq!(Refusal::Invalid.exception(), "InvalidDataException");
}

/// The one known divergence from managed's codec, kept deliberately: an
/// integer member written `-0`, which managed reads as 0, is refused. No
/// producer writes it.
#[test]
fn an_integer_written_negative_zero_is_refused() {
    let operation = OperationId::parse(OPERATION).unwrap();
    let status = String::from_utf8(status::starting(operation, 1).encode()).unwrap();
    assert!(status.contains(r#""Revision":1,"#));
    let negative = status.replace(r#""Revision":1,"#, r#""Revision":-0,"#);
    assert_eq!(
        Snapshot::decode(negative.as_bytes()),
        Err(Refusal::Malformed)
    );
    assert_eq!(
        OwnerIdentity::decode(br#"{"Pid":-0,"StartUtcTicks":1}"#),
        Err(Refusal::Malformed)
    );
    assert_eq!(
        OwnerIdentity::decode(br#"{"Pid":0,"StartUtcTicks":1}"#),
        Ok(OwnerIdentity {
            pid: 0,
            start_utc_ticks: 1
        })
    );
}
