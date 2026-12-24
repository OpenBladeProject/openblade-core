//! The 07/8C adapter-power query, C# `AdapterPowerProtocol` and
//! `AdapterPowerCommandClient`: Synapse's shared decoder of the actual and
//! recommended adapter wattage levels (`docs/synapse-adapter-wattage.md`).
//! This codec grants no I/O authority and builds no setter.
use crate::RazerReport;
use openblade_types::ProtocolValidationFailure;

/// `AdapterPowerProtocol.CommandClass`.
pub const COMMAND_CLASS: u8 = 0x07;
/// `AdapterPowerProtocol.CommandId`.
pub const COMMAND_ID: u8 = 0x8C;
/// The query's arguments and its reply's payload are both two bytes.
const PAYLOAD_LENGTH: i32 = 2;
const QUERY_ARGUMENTS: [u8; 2] = [0; 2];

/// C# `AdapterPowerState` wire values.
pub mod state {
    pub const UNKNOWN: i32 = 0;
    pub const USB_C_100W: i32 = 1;
    pub const FULL_280W: i32 = 2;
    pub const FULL_330W: i32 = 3;
    pub const USB_C_45W: i32 = 4;
    pub const USB_C_60W: i32 = 5;
    pub const USB_C_65W: i32 = 6;
    pub const USB_C_80W: i32 = 7;
    pub const USB_C_90W: i32 = 8;
    pub const BATTERY: i32 = 9;
    pub const EXPERIMENTAL_EXTERNAL: i32 = 10;
    pub const SUFFICIENT_EXTERNAL: i32 = 11;
    pub const LIMITED_EXTERNAL: i32 = 12;

    /// C# `AdapterPowerProtocol.SynapseAdapterStates`: every state the
    /// decoder can classify. `ExperimentalExternal` is not one of them.
    pub const SYNAPSE_ADAPTER_STATES: [i32; 11] = [
        BATTERY,
        USB_C_45W,
        USB_C_60W,
        USB_C_65W,
        USB_C_80W,
        USB_C_90W,
        USB_C_100W,
        FULL_280W,
        FULL_330W,
        SUFFICIENT_EXTERNAL,
        LIMITED_EXTERNAL,
    ];
}

/// C# `AdapterPowerProtocol.GetWatts`: a vendor level code's wattage. 0x10
/// is intentionally absent, and wattage order is not code order.
pub const fn watts(level: u8) -> Option<u16> {
    const LEVELS: [u16; 16] = [
        0, 40, 45, 60, 65, 80, 90, 100, 120, 130, 150, 180, 200, 230, 250, 310,
    ];
    match level {
        0x00..=0x0F => Some(LEVELS[level as usize]),
        0x11 => Some(280),
        0x12 => Some(330),
        0x13 => Some(400),
        _ => None,
    }
}

/// C# `AdapterPowerProtocol.TryDecodeQuery` of a two-byte payload: the
/// `AdapterPowerState` wire value. An unmapped actual level, or a
/// recommended level that is unmapped or zero, is `Unknown`.
pub const fn decode_levels(actual: u8, recommended: u8) -> i32 {
    let (Some(actual), Some(recommended @ 1..)) = (watts(actual), watts(recommended)) else {
        return state::UNKNOWN;
    };
    match actual {
        0 => state::BATTERY,
        // The historical USB-C names describe low power, not a connector.
        45 if actual < recommended => state::USB_C_45W,
        60 if actual < recommended => state::USB_C_60W,
        65 if actual < recommended => state::USB_C_65W,
        80 if actual < recommended => state::USB_C_80W,
        90 if actual < recommended => state::USB_C_90W,
        100 if actual < recommended => state::USB_C_100W,
        _ if actual < recommended => state::LIMITED_EXTERNAL,
        280 => state::FULL_280W,
        330 => state::FULL_330W,
        _ => state::SUFFICIENT_EXTERNAL,
    }
}

/// One 07/8C getter with its caller-selected transaction ID.
pub struct AdapterPowerQuery {
    request: RazerReport,
}

impl AdapterPowerQuery {
    /// C# `AdapterPowerProtocol.CreateQuery`.
    pub fn new(transaction: u8) -> Self {
        Self {
            request: RazerReport::create(transaction, COMMAND_CLASS, COMMAND_ID, &QUERY_ARGUMENTS)
                .expect("fixed two-byte adapter-power query"),
        }
    }

    pub fn request(&self) -> &RazerReport {
        &self.request
    }

    /// The 90-byte report, without the OS report-ID prefix.
    pub fn encode(&self) -> [u8; crate::REPORT_LENGTH] {
        self.request.encode()
    }

    /// C# `WindowsRazerHidSession` validation of this query's reply
    /// (checksum, correlation, success status, the two-byte payload), then
    /// `TryDecodeQuery`. A correlated FAILED or NOT_SUPPORTED rejection is a
    /// failure here like any other; only its caller may read it as
    /// unclassified power ([`RazerReport::is_completed_rejection`]).
    pub fn decode(&self, response: &[u8]) -> Result<i32, ProtocolValidationFailure> {
        let payload = self
            .request
            .validate_response(response, Some(PAYLOAD_LENGTH))?;
        let [actual, recommended] = payload.as_slice() else {
            return Err(ProtocolValidationFailure::PayloadLength);
        };
        Ok(decode_levels(*actual, *recommended))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::borrow::ToOwned;
    use std::collections::BTreeMap;
    use std::format;
    use std::string::String;
    use std::vec::Vec;

    /// Recorded by managed `FanStopAdapterPowerNativeVectorsTests` from
    /// `AdapterPowerProtocol`.
    #[derive(serde::Deserialize)]
    struct Vectors {
        query: String,
        states: BTreeMap<String, i32>,
        synapse: Vec<i32>,
        levels: Vec<u8>,
        decoded: Vec<Vec<i32>>,
    }

    #[test]
    fn managed_vectors_pin_the_query_the_states_and_every_level_pair() {
        let vectors: Vectors = serde_json::from_str(include_str!(
            "../../../../tools/openblade-windows-host/tests/data/fan-stop-adapter-power-vectors.json"
        ))
        .unwrap();
        let query: String = AdapterPowerQuery::new(1)
            .encode()
            .iter()
            .map(|byte| format!("{byte:02X}"))
            .collect();
        assert_eq!(query, vectors.query);

        let named = [
            ("Unknown", state::UNKNOWN),
            ("UsbCPower100W", state::USB_C_100W),
            ("FullPower280W", state::FULL_280W),
            ("FullPower330W", state::FULL_330W),
            ("UsbCPower45W", state::USB_C_45W),
            ("UsbCPower60W", state::USB_C_60W),
            ("UsbCPower65W", state::USB_C_65W),
            ("UsbCPower80W", state::USB_C_80W),
            ("UsbCPower90W", state::USB_C_90W),
            ("Battery", state::BATTERY),
            ("ExperimentalExternal", state::EXPERIMENTAL_EXTERNAL),
            ("SufficientExternal", state::SUFFICIENT_EXTERNAL),
            ("LimitedExternal", state::LIMITED_EXTERNAL),
        ];
        let named: BTreeMap<String, i32> = named
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect();
        assert_eq!(named, vectors.states);

        let mut synapse = state::SYNAPSE_ADAPTER_STATES.to_vec();
        synapse.sort_unstable();
        assert_eq!(synapse, vectors.synapse);

        assert_eq!(vectors.decoded.len(), vectors.levels.len());
        for (row, &actual) in vectors.decoded.iter().zip(&vectors.levels) {
            assert_eq!(row.len(), vectors.levels.len());
            for (&expected, &recommended) in row.iter().zip(&vectors.levels) {
                assert_eq!(
                    decode_levels(actual, recommended),
                    expected,
                    "{actual:#04x} {recommended:#04x}"
                );
            }
        }
    }

    #[test]
    fn levels_follow_synapse_codes_with_0x10_absent() {
        assert_eq!(watts(0x00), Some(0));
        assert_eq!(watts(0x0F), Some(310));
        assert_eq!(watts(0x10), None);
        assert_eq!(watts(0x11), Some(280));
        assert_eq!(watts(0x12), Some(330));
        assert_eq!(watts(0x13), Some(400));
        assert_eq!(watts(0x14), None);
    }

    /// C# `TryDecodeQuery`'s branches.
    #[test]
    fn levels_decode_to_managed_states() {
        let cases = [
            ((0x00, 0x11), state::BATTERY),
            ((0x02, 0x11), state::USB_C_45W),
            ((0x03, 0x11), state::USB_C_60W),
            ((0x04, 0x11), state::USB_C_65W),
            ((0x05, 0x11), state::USB_C_80W),
            ((0x06, 0x11), state::USB_C_90W),
            ((0x07, 0x11), state::USB_C_100W),
            ((0x08, 0x11), state::LIMITED_EXTERNAL),
            ((0x07, 0x07), state::SUFFICIENT_EXTERNAL),
            ((0x11, 0x11), state::FULL_280W),
            ((0x12, 0x11), state::FULL_330W),
            ((0x13, 0x12), state::SUFFICIENT_EXTERNAL),
            ((0x10, 0x11), state::UNKNOWN),
            ((0x11, 0x00), state::UNKNOWN),
            ((0x11, 0x10), state::UNKNOWN),
        ];
        for ((actual, recommended), expected) in cases {
            assert_eq!(
                decode_levels(actual, recommended),
                expected,
                "{actual:#x} {recommended:#x}"
            );
        }
        for value in [0u8, 1, 2, 3, 4, 5, 6, 7, 8, 0x11, 0x12, 0x13] {
            let decoded = decode_levels(value, 0x12);
            assert!(state::SYNAPSE_ADAPTER_STATES.contains(&decoded));
        }
    }

    fn reply(query: &AdapterPowerQuery, status: u8, payload: &[u8]) -> [u8; 90] {
        let mut response = query.encode();
        response[0] = status;
        response[5] = payload.len() as u8;
        response[8..8 + payload.len()].copy_from_slice(payload);
        response[88] = crate::calculate_checksum(&response).unwrap();
        response
    }

    #[test]
    fn the_query_is_exactly_07_8c_with_two_zero_arguments() {
        let report = AdapterPowerQuery::new(1).encode();
        assert_eq!(report[1], 1);
        assert_eq!((report[5], report[6], report[7]), (2, 0x07, 0x8C));
        assert_eq!(&report[8..10], &[0, 0]);
    }

    #[test]
    fn only_a_correlated_successful_two_byte_reply_decodes() {
        let query = AdapterPowerQuery::new(1);
        assert_eq!(
            query.decode(&reply(&query, 2, &[0x00, 0x11])),
            Ok(state::BATTERY)
        );
        assert_eq!(
            query.decode(&reply(&query, 3, &[0x00, 0x11])),
            Err(ProtocolValidationFailure::Status)
        );
        assert_eq!(
            query.decode(&reply(&query, 2, &[0x00])),
            Err(ProtocolValidationFailure::PayloadLength)
        );
        let other = AdapterPowerQuery::new(2);
        assert_eq!(
            query.decode(&reply(&other, 2, &[0x00, 0x11])),
            Err(ProtocolValidationFailure::TransactionMismatch)
        );
        let mut corrupt = reply(&query, 2, &[0x00, 0x11]);
        corrupt[88] ^= 1;
        assert_eq!(
            query.decode(&corrupt),
            Err(ProtocolValidationFailure::Checksum)
        );
    }
}
