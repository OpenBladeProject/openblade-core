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
