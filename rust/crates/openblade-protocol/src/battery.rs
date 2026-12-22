//! Exact RZ09-0581 policy and full Power Mode Control codecs.
//! BatteryValidationProtocol/TemporaryFullChargeProtocol and pinned 0581 fixture.
//! Captured BIOS is provenance, never a production admission gate.
use crate::RazerReport;
use core::fmt;
use openblade_types::ProtocolValidationFailure;
pub const CONFIRMATION_READS: usize = 9;
pub const CONFIRMATION_INTERVAL_MS: u64 = 250;

/// The four defined bits of the shared Power Mode Control byte (07/8F reads
/// it, 07/0F replaces it whole; C# `TemporaryFullChargeProtocol`). Native code
/// that decodes or sends the byte names its bits from here. The journal record
/// in `openblade-domain` keeps its own literal values.
pub const CPU_BOOST: u8 = 0x01;
pub const MAXIMUM_FANS: u8 = 0x02;
pub const TEMPORARY_FULL_CHARGE: u8 = 0x04;
pub const LOCAL_DIMMING: u8 = 0x08;
pub fn admitted_limit(limit: u8) -> bool {
    (50..=80).contains(&limit) && limit.is_multiple_of(5)
}
pub fn valid_policy(raw: u8) -> bool {
    raw == 0x50 || raw & 0x80 != 0 && admitted_limit(raw & 0x7f)
}
pub fn target(enabled: bool, limit: u8) -> Option<u8> {
    admitted_limit(limit).then_some(if enabled { 0x80 | limit } else { 0x50 })
}
pub fn policy_query(id: u8) -> RazerReport {
    RazerReport::create(id, 7, 0x92, &[0]).expect("fixed policy query")
}
pub fn temporary_query(id: u8) -> RazerReport {
    RazerReport::create(id, 7, 0x8f, &[0]).expect("fixed temporary query")
}
pub fn setter(id: u8, raw: u8) -> Option<RazerReport> {
    valid_policy(raw)
        .then(|| RazerReport::create(id, 7, 0x12, &[raw]).expect("fixed policy setter"))
}
pub fn policy(query: &RazerReport, reply: &[u8]) -> Result<u8, ProtocolValidationFailure> {
    let p = query.validate_response(reply, Some(1))?;
    let raw = p.as_slice()[0];
    if valid_policy(raw) {
        Ok(raw)
    } else {
        Err(ProtocolValidationFailure::PayloadValidator)
    }
}
pub fn power_flags(query: &RazerReport, reply: &[u8]) -> Result<u8, ProtocolValidationFailure> {
    let p = query.validate_response(reply, Some(1))?;
    let raw = p.as_slice()[0];
    if power_flags_defined(raw) {
        Ok(raw)
    } else {
        Err(ProtocolValidationFailure::PayloadValidator)
    }
}
/// Whether a Power Mode Control byte sets only its four defined bits.
pub const fn power_flags_defined(flags: u8) -> bool {
    flags & !(CPU_BOOST | MAXIMUM_FANS | TEMPORARY_FULL_CHARGE | LOCAL_DIMMING) == 0
}
pub fn temporary(query: &RazerReport, reply: &[u8]) -> Result<bool, ProtocolValidationFailure> {
    power_flags(query, reply).map(|raw| raw & TEMPORARY_FULL_CHARGE != 0)
}
/// The whole byte a full-charge write sends and its readback must show.
pub const fn temporary_target(enabled: bool) -> u8 {
    if enabled { TEMPORARY_FULL_CHARGE } else { 0 }
}
/// SET replaces the whole byte. This typed writer admits only TFC, never a merge.
pub fn temporary_setter(id: u8, enabled: bool) -> RazerReport {
    RazerReport::create(id, 7, 0x0f, &[temporary_target(enabled)]).expect("fixed temporary setter")
}
pub fn temporary_write_admitted(flags: u8) -> bool {
    temporary_write_refusal(flags).is_none()
}

/// The settings a full-charge write would also replace, or `None` when the
/// byte admits it. `flags` is a byte `power_flags` decoded.
pub fn temporary_write_refusal(flags: u8) -> Option<TemporaryWriteRefusal> {
    let others = flags & !TEMPORARY_FULL_CHARGE;
    (others != 0).then_some(TemporaryWriteRefusal(others))
}

/// Why a full-charge write is refused; displays managed's
/// `TemporaryFullChargeProtocol.OtherSettingsBlockMessage`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TemporaryWriteRefusal(u8);

impl fmt::Display for TemporaryWriteRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OpenBlade won't change temporary full charge because it would also change other laptop settings that are on (")?;
        for (index, name) in other_setting_names(self.0).enumerate() {
            if index != 0 {
                f.write_str(", ")?;
            }
            f.write_str(name)?;
        }
        f.write_str(").")
    }
}

/// The plain names of the set bits other than temporary full charge, in
/// managed's order (`TemporaryFullChargeProtocol.DescribeOtherSettings`).
pub fn other_setting_names(flags: u8) -> impl Iterator<Item = &'static str> {
    [
        (LOCAL_DIMMING, "local dimming"),
        (CPU_BOOST, "CPU boost"),
        (MAXIMUM_FANS, "maximum fan speed"),
    ]
    .into_iter()
    .filter(move |(bit, _)| flags & bit != 0)
    .map(|(_, name)| name)
}
pub fn acknowledge(
    command: &RazerReport,
    reply: &[u8],
    target: u8,
) -> Result<(), ProtocolValidationFailure> {
    if command.validate_response(reply, Some(1))?.as_slice() == [target] {
        Ok(())
    } else {
        Err(ProtocolValidationFailure::PayloadValidator)
    }
}

#[cfg(test)]
mod tests;
