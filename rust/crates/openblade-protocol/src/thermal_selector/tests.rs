use super::*;
use crate::calculate_checksum;

const CHANNELS: [(ThermalChannel, u8); 2] =
    [(ThermalChannel::First, 1), (ThermalChannel::Second, 2)];

fn reply(transaction: u8, class: u8, command: u8, payload: &[u8]) -> [u8; 90] {
    let mut reply = RazerReport::create(transaction, class, command, payload)
        .unwrap()
        .encode();
    reply[0] = 2;
    reply[88] = calculate_checksum(&reply).unwrap();
    reply
}

#[test]
fn the_request_is_the_two_channel_getter_with_the_model_profile() {
    for profile in [0, 1] {
        for echo in [false, true] {
            for (channel, byte) in CHANNELS {
                let request = ThermalSelectorQuery::new(0x1F, profile, echo, channel)
                    .request()
                    .encode();
                let mut expected = [0; 90];
                expected[1] = 0x1F;
                expected[5] = 4;
                expected[6] = 0x0D;
                expected[7] = 0x82;
                expected[8] = profile;
                expected[9] = byte;
                expected[88] = calculate_checksum(&expected).unwrap();
                assert_eq!(request, expected);
            }
        }
    }
}

/// Only the channel and, where the model requires it, the profile decide.
#[test]
fn every_mode_and_fan_byte_is_an_answer_but_a_foreign_channel_is_not() {
    for (channel, byte) in CHANNELS {
        for profile in [0, 1] {
            for echo in [false, true] {
                let query = ThermalSelectorQuery::new(7, profile, echo, channel);
                let accepts = |payload: [u8; 4]| {
                    query.accepts(query.decode(&reply(7, 0x0D, 0x82, &payload)).unwrap())
                };
                for value in 0..=255 {
                    assert!(accepts([profile, byte, value, 0]));
                    assert!(accepts([profile, byte, 0, value]));
                    assert_eq!(accepts([profile, value, 0, 0]), value == byte);
                    assert_eq!(accepts([value, byte, 0, 0]), !echo || value == profile);
                }
            }
        }
    }
}

#[test]
fn a_faulty_envelope_never_decodes() {
    let query = ThermalSelectorQuery::new(7, 1, true, ThermalChannel::First);
    let good = [1, 1, 0, 0];
    let mut busy = reply(7, 0x0D, 0x82, &good);
    busy[0] = 1;
    let mut rejected = reply(7, 0x0D, 0x82, &good);
    rejected[0] = 5;
    let mut corrupt = reply(7, 0x0D, 0x82, &good);
    corrupt[88] ^= 0xFF;
    for (response, failure) in [
        (busy, ProtocolValidationFailure::Status),
        (rejected, ProtocolValidationFailure::Status),
        (corrupt, ProtocolValidationFailure::Checksum),
        (
            reply(8, 0x0D, 0x82, &good),
            ProtocolValidationFailure::TransactionMismatch,
        ),
        (
            reply(7, 0x07, 0x82, &good),
            ProtocolValidationFailure::CommandClassMismatch,
        ),
        (
            reply(7, 0x0D, 0x02, &good),
            ProtocolValidationFailure::CommandIdMismatch,
        ),
        (
            reply(7, 0x0D, 0x82, &good[..3]),
            ProtocolValidationFailure::PayloadLength,
        ),
    ] {
        assert_eq!(query.decode(&response), Err(failure));
    }
    assert_eq!(
        query.decode(&reply(7, 0x0D, 0x82, &good)[..89]),
        Err(ProtocolValidationFailure::EnvelopeLength)
    );
}

/// The row judges a level, so every byte decodes; the wrong component or a
/// profile the model must repeat does not.
#[test]
fn the_level_getter_accepts_only_its_own_component_and_profile() {
    use CustomPerformanceComponent::{Cpu, Gpu};
    for (component, byte) in [(Cpu, 1), (Gpu, 2)] {
        for profile in [0, 1] {
            for echo in [false, true] {
                let query = StoredLevelQuery::new(7, profile, echo, component);
                let mut expected = reply(7, 0x0D, 0x87, &[profile, byte, 0]);
                expected[0] = 0;
                assert_eq!(query.request().encode(), expected);
                let decode = |payload: [u8; 3]| query.decode(&reply(7, 0x0D, 0x87, &payload));
                for value in 0..=255 {
                    assert_eq!(decode([profile, byte, value]), Ok(value));
                    assert_eq!(decode([profile, value, 1]).is_ok(), value == byte);
                    assert_eq!(decode([value, byte, 1]).is_ok(), !echo || value == profile);
                }
                for faulty in [
                    reply(8, 0x0D, 0x87, &[profile, byte, 1]),
                    reply(7, 0x0D, 0x82, &[profile, byte, 1]),
                    reply(7, 0x0D, 0x87, &[profile, byte, 1, 0]),
                ] {
                    let fault = query.decode(&faulty).unwrap_err();
                    assert_ne!(fault, ProtocolValidationFailure::PayloadValidator);
                }
            }
        }
    }
}

#[test]
fn a_reply_reports_its_mode_and_fan_bytes_in_order() {
    let query = ThermalSelectorQuery::new(7, 0, false, ThermalChannel::First);
    let read = query.decode(&reply(7, 0x0D, 0x82, &[0, 1, 6, 1])).unwrap();
    assert_eq!(read.state(), [6, 1]);
}
