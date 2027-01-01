extern crate std;
use super::*;
use crate::calculate_checksum;
use serde_json::Value;
use std::{vec, vec::Vec};

const SETTINGS: [(&str, Setting); 8] = [
    ("startup-animation-on", Setting::StartupAnimation(true)),
    ("startup-animation-off", Setting::StartupAnimation(false)),
    (
        "function-key-primary-function",
        Setting::FunctionKeyPrimary(FunctionKeyMode::FunctionKeys),
    ),
    (
        "function-key-primary-multimedia",
        Setting::FunctionKeyPrimary(FunctionKeyMode::MultimediaKeys),
    ),
    ("gaming-mode-on", Setting::GamingMode(true)),
    ("gaming-mode-off", Setting::GamingMode(false)),
    (
        "microphone-mute-indicator-on",
        Setting::MicrophoneMuteIndicator(true),
    ),
    (
        "microphone-mute-indicator-off",
        Setting::MicrophoneMuteIndicator(false),
    ),
];

fn base64(text: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bits = 0u32;
    let mut count = 0;
    let mut out = Vec::new();
    for byte in text.bytes().filter(|b| *b != b'=') {
        let value = ALPHABET.iter().position(|a| *a == byte).unwrap() as u32;
        bits = (bits << 6) | value;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    out
}

/// A correlated reply to `request` with `status` and `payload`.
fn reply(request: &RazerReport, status: u8, payload: &[u8]) -> Vec<u8> {
    let bytes = request.encode();
    let mut response = RazerReport::create(bytes[1], bytes[6], bytes[7], payload)
        .unwrap()
        .encode();
    response[0] = status;
    response[88] = calculate_checksum(&response).unwrap();
    response.to_vec()
}

/// Every setter this codec builds is exactly one `oneShotOnly` command of
/// the reviewed managed production fixture for exact RZ09-0581, with that
/// command's expected acknowledgement, and the fixture has no other.
#[test]
fn setters_are_the_reviewed_rz09_0581_one_shot_commands() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../../src/OpenBlade.Protocol/Fixtures/Rz09_0581_02e0_3_01_BatteryProduction.json"
    ))
    .unwrap();
    let rows: Vec<&Value> = fixture
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["oneShotOnly"] == true)
        .collect();
    assert_eq!(rows.len(), SETTINGS.len());
    for (action, setting) in SETTINGS {
        let row = rows
            .iter()
            .find(|row| row["action"] == action)
            .unwrap_or_else(|| panic!("{action}"));
        assert_eq!(row["device"]["model"], "RZ09-0581");
        assert_eq!(row["device"]["vendorId"], 0x1532);
        assert_eq!(row["device"]["productId"], 0x02e0);
        let set = LaptopControlSet::new(7, setting);
        let bytes = set.request().encode();
        let payload = base64(row["payload"].as_str().unwrap());
        assert_eq!(u64::from(bytes[6]), row["commandClass"].as_u64().unwrap());
        assert_eq!(u64::from(bytes[7]), row["commandId"].as_u64().unwrap());
        assert_eq!(usize::from(bytes[5]), payload.len(), "{action}");
        assert_eq!(&bytes[8..8 + payload.len()], payload.as_slice(), "{action}");
        let expected = base64(row["expectedResponsePayload"].as_str().unwrap());
        assert_eq!(set.expected, expected.as_slice(), "{action}");
        assert_eq!(set.acknowledge(&reply(set.request(), 2, &expected)), Ok(()));
    }
}

/// Managed `ExecuteSetterAsync` compares the whole acknowledged payload,
/// its length included, with the expected one.
#[test]
fn an_acknowledgement_must_be_the_exact_expected_payload() {
    let set = LaptopControlSet::new(9, Setting::GamingMode(true));
    let request = set.request().clone();
    assert_eq!(
        set.acknowledge(&reply(&request, 2, &[1, 0, 0, 0])),
        Err(ProtocolValidationFailure::PayloadValidator)
    );
    assert_eq!(
        set.acknowledge(&reply(&request, 2, &[0x32, 0x0A, 0])),
        Err(ProtocolValidationFailure::PayloadLength)
    );
    assert_eq!(
        set.acknowledge(&reply(&request, 3, &[0x32, 0x0A, 0, 0])),
        Err(ProtocolValidationFailure::Status)
    );
    let other = LaptopControlSet::new(8, Setting::GamingMode(true));
    assert_eq!(
        set.acknowledge(&reply(other.request(), 2, &[0x32, 0x0A, 0, 0])),
        Err(ProtocolValidationFailure::TransactionMismatch)
    );
}

/// One getter: its readable, its class, command and size, its request
/// arguments, and each reply payload with the value it decodes to.
type QueryCase<'a> = (
    Readable,
    [u8; 3],
    &'a [u8],
    &'a [(&'a [u8], Option<Setting>)],
);

/// The three getters' requests and decoders, as the managed protocol
/// classes build and decode them.
#[test]
fn queries_decode_only_the_managed_values() {
    let cases: [QueryCase; 3] = [
        (
            Readable::StartupAnimation,
            [0x0F, 0x98, 1],
            &[0x00],
            &[
                (&[0x00], Some(Setting::StartupAnimation(true))),
                (&[0x01], Some(Setting::StartupAnimation(false))),
                (&[0x02], None),
            ],
        ),
        (
            Readable::FunctionKeyPrimary,
            [0x02, 0x86, 2],
            &[0x01, 0x00],
            &[
                (
                    &[0x01, 0x00],
                    Some(Setting::FunctionKeyPrimary(FunctionKeyMode::FunctionKeys)),
                ),
                (
                    &[0x01, 0x01],
                    Some(Setting::FunctionKeyPrimary(FunctionKeyMode::MultimediaKeys)),
                ),
                (&[0x00, 0x00], None),
                (&[0x01, 0x02], None),
            ],
        ),
        (
            Readable::GamingMode,
            [0x00, 0x88, 4],
            &[0, 0, 0, 0],
            &[
                (&[0, 0, 0, 0], Some(Setting::GamingMode(false))),
                (&[1, 0, 0, 0], Some(Setting::GamingMode(true))),
                (&[2, 0, 0, 0], None),
                (&[1, 0, 0, 1], None),
            ],
        ),
    ];
    for (readable, [class, command, length], arguments, replies) in cases {
        let query = LaptopControlQuery::new(5, readable);
        let bytes = query.request().encode();
        assert_eq!((bytes[1], bytes[6], bytes[7]), (5, class, command));
        assert_eq!(&bytes[8..8 + usize::from(bytes[5])], arguments);
        for (payload, expected) in replies {
            let decoded = query.decode(&reply(query.request(), 2, payload));
            assert_eq!(
                decoded,
                expected.ok_or(ProtocolValidationFailure::PayloadValidator),
                "{readable:?} {payload:?}"
            );
        }
        let short = vec![0; usize::from(length) + 1];
        assert_eq!(
            query.decode(&reply(query.request(), 2, &short)),
            Err(ProtocolValidationFailure::PayloadLength)
        );
    }
    assert_eq!(Setting::MicrophoneMuteIndicator(true).readable(), None);
}
