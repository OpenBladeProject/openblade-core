//! Replays the managed results `CoolingPadNativeVectorsTests` recorded.
extern crate std;

use super::*;
use serde_json::Value;
use std::vec::Vec;

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../tools/openblade-windows-host/tests/data/cooling-pad-vectors.json"
    ))
    .unwrap()
}

fn bytes(value: &Value) -> Vec<u8> {
    let text = value.as_str().unwrap().as_bytes();
    text.chunks_exact(2)
        .map(|pair| u8::from_str_radix(core::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn int(value: &Value) -> i32 {
    value.as_i64().unwrap().try_into().unwrap()
}

fn colors(value: &Value) -> Vec<Color> {
    let colors = value.as_array().unwrap().iter();
    colors
        .map(|color| bytes(color).try_into().unwrap())
        .collect()
}

fn profile(value: i32) -> LightingProfile {
    match value {
        0 => LightingProfile::Active,
        1 => LightingProfile::Stored,
        _ => panic!("undefined profile"),
    }
}

fn effect(value: &Value) -> LightingConfiguration {
    let byte = |name: &str| value[name].as_u64().unwrap().try_into().unwrap();
    LightingConfiguration::new(
        profile(int(&value["profile"])),
        byte("effect"),
        byte("flags"),
        byte("rate"),
        &colors(&value["colors"]),
    )
    .unwrap()
}

fn command(name: &str, arguments: &Value) -> Option<Command> {
    let argument = |index: usize| int(&arguments[index]);
    Some(match name {
        "fanQuery" => Command::fan_query(FanOwner::from_wire(argument(0)).unwrap()),
        "targetQuery" => Command::target_query(),
        "deviceModeQuery" => Command::device_mode_query(),
        "regionQuery" => Command::region_query(),
        "brightnessQuery" => Command::brightness_query(argument(0) as u8),
        "effectQuery" => Command::effect_query(profile(argument(0))),
        "fanSet" => {
            return Command::fan_set(FanConfiguration {
                owner: FanOwner::from_wire(argument(0)).unwrap(),
                preset: FanPreset::from_wire(argument(1)).unwrap(),
                configured_rpm: argument(2),
            });
        }
        "demandSet" => return Command::demand_set(argument(0)),
        "deviceModeSet" => Command::device_mode_set(DeviceMode::from_wire(argument(0)).unwrap()),
        "brightnessSet" => Command::brightness_set(argument(0) as u8),
        "effectSet" => Command::effect_set(&effect(&arguments[0])),
        "frameSet" => Command::frame_set(&colors(arguments).try_into().unwrap()),
        _ => panic!("unknown command {name}"),
    })
}

#[test]
fn every_command_encodes_as_managed_does() {
    let vectors = vectors();
    let rows = vectors["commands"].as_array().unwrap();
    assert_eq!(rows.len(), 111);
    for row in rows {
        let command = command(row["command"].as_str().unwrap(), &row["arguments"]);
        assert_eq!(command.is_none(), row["payload"].is_null(), "{row}");
        let Some(command) = command else { continue };
        let code = bytes(&row["code"].as_str().unwrap().replace('/', "").into());
        assert_eq!(command.code(), (code[0], code[1]), "{row}");
        assert_eq!(
            command.request.payload.as_slice(),
            bytes(&row["payload"]),
            "{row}"
        );
        // `SourceBackedCoolingPadDevice.Execute` fixes the transaction ID.
        let transaction = if code[0] == 0x0F { 0x1F } else { 0x02 };
        assert_eq!(command.request().encode()[1], transaction);
    }
}

/// A successful reply to `command` with this payload.
fn reply(command: &Command, payload: &[u8]) -> [u8; crate::REPORT_LENGTH] {
    let mut report = RazerReport::create(
        command.request.transaction_id,
        command.request.command_class,
        command.request.command_id,
        payload,
    )
    .unwrap()
    .encode();
    report[0] = 2;
    report
}

#[test]
fn every_reply_is_judged_and_decoded_as_managed_does() {
    let vectors = vectors();
    let rows = vectors["replies"].as_array().unwrap();
    assert_eq!(rows.len(), 147);
    for row in rows {
        let name = row["command"].as_str().unwrap();
        let argument = &row["argument"];
        let command = command(name, &Value::Array([argument.clone()].into())).unwrap();
        let payload = bytes(&row["payload"]);
        let judged = command.validate(&reply(&command, &payload));
        assert_eq!(judged.is_ok(), row["accepted"].as_bool().unwrap(), "{row}");
        let payload = match judged {
            Ok(accepted) => accepted,
            Err(fault) => {
                // A refused length names no content; refused content keeps it.
                let content = fault.failure == ProtocolValidationFailure::PayloadValidator;
                assert!(content || fault.failure == ProtocolValidationFailure::PayloadLength);
                assert_eq!(fault.rejected.is_some(), content);
                continue;
            }
        };
        let payload = payload.as_slice();
        let decoded = &row["decoded"];
        match name {
            "fanQuery" => {
                let owner = FanOwner::from_wire(int(argument)).unwrap();
                let fan = decode_fan(payload, owner).unwrap();
                let values = [fan.owner as i32, fan.preset as i32, fan.configured_rpm];
                assert_eq!(values, [0, 1, 2].map(|index| int(&decoded[index])));
            }
            "targetQuery" => {
                let target = decode_target(payload[2]).map(i64::from);
                assert_eq!(target, decoded.as_i64());
            }
            "deviceModeQuery" => {
                assert_eq!(decode_device_mode(payload).unwrap() as i32, int(decoded));
            }
            "regionQuery" => assert_eq!(i32::from(decode_region(payload).unwrap()), int(decoded)),
            "brightnessQuery" => assert_eq!(i32::from(payload[2]), int(decoded)),
            "effectQuery" => {
                let light = decode_effect(payload, profile(int(argument)));
                assert_eq!(
                    light,
                    (!decoded.is_null()).then(|| effect(decoded)),
                    "{row}"
                );
            }
            _ => assert_eq!(name, "demandSet"),
        }
    }
}

#[test]
fn a_reply_keeps_the_shared_envelope_precedence() {
    let command = Command::demand_set(1500).unwrap();
    let mut refused = reply(&command, &[1, 5, 30]);
    refused[0] = 3;
    assert_eq!(
        command.validate(&refused),
        Err(ReplyFault {
            failure: ProtocolValidationFailure::Status,
            rejected: None
        })
    );
    refused[88] ^= 1;
    assert_eq!(
        command.validate(&refused).unwrap_err().failure,
        ProtocolValidationFailure::Checksum
    );
}

#[test]
fn a_readback_confirms_only_the_fields_the_firmware_stores() {
    let vectors = vectors();
    let rows = vectors["confirmations"].as_array().unwrap();
    assert_eq!(rows.len(), 169);
    for row in rows {
        let confirmed = effect(&row["requested"]).confirmed_by(&effect(&row["readback"]));
        assert_eq!(confirmed, row["confirmed"].as_bool().unwrap(), "{row}");
    }
}

#[test]
fn an_unreviewed_effect_is_never_built() {
    for effect in 0..=u8::MAX {
        let built = LightingConfiguration::new(LightingProfile::Stored, effect, 0, 0, &[]);
        assert_eq!(built.is_some(), matches!(effect, 0..=4 | 8), "{effect}");
    }
    assert!(LightingConfiguration::new(LightingProfile::Stored, 1, 0, 0, &[[0; 3]; 3]).is_none());
}

#[test]
fn brightness_converts_as_managed_does() {
    let vectors = vectors();
    let rows = &vectors["brightness"];
    for (percent, raw) in (0..).zip(rows[0]["percentToRaw"].as_array().unwrap()) {
        assert_eq!(percent_to_raw(percent).map(i32::from), Some(int(raw)));
    }
    assert_eq!((percent_to_raw(-1), percent_to_raw(101)), (None, None));
    for (raw, percent) in (0..=u8::MAX).zip(rows[1]["rawToPercent"].as_array().unwrap()) {
        assert_eq!(raw_to_percent(raw), int(percent));
    }
}

#[test]
fn a_keyboard_frame_averages_onto_the_strip_as_managed_does() {
    let vectors = vectors();
    let rows = vectors["strips"].as_array().unwrap();
    assert_eq!(rows.len(), 6);
    for row in rows {
        let frame: Vec<Color> = bytes(&row["frame"])
            .chunks_exact(3)
            .map(|color| color.try_into().unwrap())
            .collect();
        let size = |name: &str| row[name].as_u64().unwrap() as usize;
        let strip = mirror_strip(&frame, size("columns"), size("rows"));
        let expected = (!row["strip"].is_null()).then(|| colors(&row["strip"]));
        assert_eq!(strip.map(Vec::from), expected, "{row}");
    }
}
