//! Managed `FanStopGuardianStore` (`OpenBlade.Service/FanStopGuardianTransport.cs`):
//! the durable reservation a Service writes before it launches the guardian,
//! and the startup disposition every later Service reads from it.
//!
//! The store is `<machineData>\FanStopGuardian`. `pending.json` exists from
//! the moment a launch is reserved until the run is finished or known never
//! to have started, when it is renamed to a `{N}.completed.json` or
//! `{N}.not-started.json` receipt. Any entry named `pending.json` at startup,
//! a directory included and whatever its content, leaves the earlier
//! operation unresolved; an inspection that fails leaves it unknown. Both
//! fence Fan Stop commands and ordinary hardware writes until a person
//! reconciles them.
//!
//! The host supplies the files through [`Inspect`] and [`Files`]: it pins and
//! verifies each path (managed `VerifyProtectedPath`), and this module holds
//! the schema and the transitions.

use super::FanStopSettings;
use super::guardian::Snapshot;
use serde::Deserialize;
use std::fmt::Write as _;
use std::io;
use std::string::String;
use std::vec::Vec;

/// The store directory below the machine-data directory.
pub const DIRECTORY: &str = "FanStopGuardian";
/// The reservation of an operation that has not been resolved.
pub const PENDING: &str = "pending.json";
/// The owner's terminal result in its run root, `{N}\owner-result.json`.
pub const OWNER_RESULT: &str = "owner-result.json";
/// Managed `FanStopGuardianTransport.MaximumFrameBytes`.
pub const MAXIMUM_BYTES: usize = 8192;

/// Managed `FanStopStartupDisposition`, with its wire value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum StartupDisposition {
    Unknown = 0,
    Clear = 1,
    Unresolved = 2,
}

impl StartupDisposition {
    pub const fn wire(self) -> i32 {
        self as i32
    }
}

/// A guardian operation identity: managed's `Guid`, kept as its 32 hex
/// digits in text order.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct OperationId(u128);

impl OperationId {
    pub const EMPTY: Self = Self(0);

    /// Managed `Guid.Parse` of the `D` format (`8-4-4-4-12` hex digits, any
    /// case), the only form the reservation codec reads.
    pub fn parse(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        if bytes.len() != 36 {
            return None;
        }
        let mut value = 0u128;
        for (index, &byte) in bytes.iter().enumerate() {
            if matches!(index, 8 | 13 | 18 | 23) {
                if byte != b'-' {
                    return None;
                }
                continue;
            }
            let digit = char::from(byte).to_digit(16)?;
            value = value << 4 | u128::from(digit);
        }
        Some(Self(value))
    }

    /// Managed `Guid.TryParseExact(text, "N")`: exactly 32 hex digits, any
    /// case, as the Service passes an operation to the guardian process.
    pub fn parse_compact(text: &str) -> Option<Self> {
        if text.len() != 32 {
            return None;
        }
        text.bytes()
            .try_fold(0u128, |value, byte| {
                Some(value << 4 | u128::from(char::from(byte).to_digit(16)?))
            })
            .map(Self)
    }

    /// The `N` format: 32 lowercase hex digits, as managed names receipts.
    pub fn compact(&self) -> String {
        std::format!("{:032x}", self.0)
    }

    /// The `D` format, as managed writes the reservation.
    pub fn hyphenated(&self) -> String {
        let digits = self.compact();
        std::format!(
            "{}-{}-{}-{}-{}",
            &digits[..8],
            &digits[8..12],
            &digits[12..16],
            &digits[16..20],
            &digits[20..]
        )
    }
}

/// Managed `FanStopGuardianReservation`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reservation {
    pub operation_id: OperationId,
    pub service_pid: i32,
    pub service_start_utc_ticks: i64,
    pub settings: FanStopSettings,
}

impl Reservation {
    /// The bytes managed writes: `System.Text.Json` with no naming policy,
    /// members in declaration order and enums as numbers.
    pub fn encode(&self) -> Vec<u8> {
        let s = &self.settings;
        let mut text = String::new();
        let _ = write!(
            text,
            "{{\"OperationId\":\"{}\",\"ServicePid\":{},\"ServiceStartUtcTicks\":{},\"Settings\":{{\
             \"EndMode\":{},\"CpuLimitCelsius\":{},\"GpuLimitCelsius\":{},\
             \"CpuImmediateCutoffCelsius\":{},\"GpuImmediateCutoffCelsius\":{},\
             \"SecondsAboveLimit\":{},\"AutomaticEnabled\":{},\"AutomaticCpuBelowCelsius\":{},\
             \"AutomaticGpuBelowCelsius\":{},\"SecondsBelowLimits\":{}}}}}",
            self.operation_id.hyphenated(),
            self.service_pid,
            self.service_start_utc_ticks,
            s.end_mode,
            s.cpu_limit_celsius,
            s.gpu_limit_celsius,
            s.cpu_immediate_cutoff_celsius,
            s.gpu_immediate_cutoff_celsius,
            s.seconds_above_limit,
            s.automatic_enabled,
            s.automatic_cpu_below_celsius,
            s.automatic_gpu_below_celsius,
            s.seconds_below_limits,
        );
        text.into_bytes()
    }

    /// Managed `ReadReservation`'s decode and checks of `bytes` for
    /// `operation`: the codec's strict members (exact names, no unknown or
    /// repeated member, integers only, `Settings` optional over its
    /// defaults), then a matching operation, a positive process identity
    /// and start time, and well-formed settings.
    pub fn decode(bytes: &[u8], operation: OperationId) -> io::Result<Self> {
        if bytes.is_empty() || bytes.len() > MAXIMUM_BYTES {
            return Err(invalid("Invalid guardian reservation."));
        }
        // System.Text.Json skips a UTF-8 byte order mark on a stream.
        let body = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        let wire: Wire = serde_json::from_slice(body)
            .map_err(|_| invalid("Guardian reservation is malformed."))?;
        let settings = wire
            .settings
            .map_or(Some(FanStopSettings::default()), |settings| {
                settings.map(WireSettings::into_settings)
            });
        let value =
            OperationId::parse(&wire.operation_id)
                .zip(settings)
                .map(|(operation_id, settings)| Self {
                    operation_id,
                    service_pid: wire.service_pid,
                    service_start_utc_ticks: wire.service_start_utc_ticks,
                    settings,
                });
        match value {
            Some(value)
                if value.operation_id == operation
                    && value.service_pid > 0
                    && value.service_start_utc_ticks > 0
                    && value.settings.is_well_formed() =>
            {
                Ok(value)
            }
            Some(_) => Err(invalid(
                "Guardian reservation does not match this operation.",
            )),
            None => Err(invalid("Guardian reservation is malformed.")),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    #[serde(rename = "OperationId")]
    operation_id: String,
    #[serde(rename = "ServicePid")]
    service_pid: i32,
    #[serde(rename = "ServiceStartUtcTicks")]
    service_start_utc_ticks: i64,
    /// Absent takes the initialiser; `null` is a value the checks refuse.
    #[serde(rename = "Settings", default, deserialize_with = "present")]
    settings: Option<Option<WireSettings>>,
}

fn present<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<WireSettings>>, D::Error> {
    Option::<WireSettings>::deserialize(deserializer).map(Some)
}

/// Managed `FanStopSettings` on this codec: every member optional over its
/// initialiser.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, default, rename_all = "PascalCase")]
struct WireSettings {
    end_mode: i32,
    cpu_limit_celsius: i32,
    gpu_limit_celsius: i32,
    cpu_immediate_cutoff_celsius: i32,
    gpu_immediate_cutoff_celsius: i32,
    seconds_above_limit: i32,
    automatic_enabled: bool,
    automatic_cpu_below_celsius: i32,
    automatic_gpu_below_celsius: i32,
    seconds_below_limits: i32,
}

impl Default for WireSettings {
    fn default() -> Self {
        let d = FanStopSettings::default();
        Self {
            end_mode: d.end_mode,
            cpu_limit_celsius: d.cpu_limit_celsius,
            gpu_limit_celsius: d.gpu_limit_celsius,
            cpu_immediate_cutoff_celsius: d.cpu_immediate_cutoff_celsius,
            gpu_immediate_cutoff_celsius: d.gpu_immediate_cutoff_celsius,
            seconds_above_limit: d.seconds_above_limit,
            automatic_enabled: d.automatic_enabled,
            automatic_cpu_below_celsius: d.automatic_cpu_below_celsius,
            automatic_gpu_below_celsius: d.automatic_gpu_below_celsius,
            seconds_below_limits: d.seconds_below_limits,
        }
    }
}

impl WireSettings {
    fn into_settings(self) -> FanStopSettings {
        FanStopSettings {
            end_mode: self.end_mode,
            cpu_limit_celsius: self.cpu_limit_celsius,
            gpu_limit_celsius: self.gpu_limit_celsius,
            cpu_immediate_cutoff_celsius: self.cpu_immediate_cutoff_celsius,
            gpu_immediate_cutoff_celsius: self.gpu_immediate_cutoff_celsius,
            seconds_above_limit: self.seconds_above_limit,
            automatic_enabled: self.automatic_enabled,
            automatic_cpu_below_celsius: self.automatic_cpu_below_celsius,
            automatic_gpu_below_celsius: self.automatic_gpu_below_celsius,
            seconds_below_limits: self.seconds_below_limits,
        }
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// The read-only view of the store that startup needs.
pub trait Inspect {
    /// Verifies the machine-data directory; then whether the store directory
    /// exists and, when it does, verifies it too.
    fn verify_store(&self) -> io::Result<bool>;
    /// Whether the verified store holds an entry named `name` ignoring ASCII
    /// case, a directory included.
    fn contains(&self, name: &str) -> io::Result<bool>;
}

/// The store's writes, each durable before it returns.
pub trait Files: Inspect {
    /// Creates the store directory when it is missing, then verifies it.
    fn create_store(&self) -> io::Result<()>;
    /// Creates `name` with `bytes`, refusing an existing entry.
    fn create_new(&self, name: &str, bytes: &[u8]) -> io::Result<()>;
    /// Verifies and reads `name`, at most `limit + 1` bytes of it.
    fn read(&self, name: &str, limit: usize) -> io::Result<Vec<u8>>;
    /// Renames `from` to `to` in the store, refusing an existing `to`.
    fn rename(&self, from: &str, to: &str) -> io::Result<()>;
    /// Verifies `operation`'s run root and its [`OWNER_RESULT`], then reads
    /// at most `limit + 1` bytes of it.
    fn read_owner_result(&self, operation: OperationId, limit: usize) -> io::Result<Vec<u8>>;
}

/// Managed `InspectStartup`: Clear without a store or without a pending
/// entry, Unresolved with one, and Unknown when any check fails.
pub fn inspect_startup(files: &impl Inspect) -> StartupDisposition {
    let inspected = files.verify_store().and_then(|exists| {
        Ok(if exists && files.contains(PENDING)? {
            StartupDisposition::Unresolved
        } else {
            StartupDisposition::Clear
        })
    });
    inspected.unwrap_or(StartupDisposition::Unknown)
}

/// Managed `Reserve`: well-formed settings, a non-empty operation and a
/// Clear startup, then `pending.json` created new.
pub fn reserve(files: &impl Files, reservation: &Reservation) -> io::Result<()> {
    if !reservation.settings.is_well_formed() {
        return Err(invalid("Guardian thermal settings are invalid."));
    }
    if reservation.operation_id == OperationId::EMPTY
        || inspect_startup(files) != StartupDisposition::Clear
    {
        return Err(io::Error::other(
            "An earlier guardian operation needs read-only reconciliation.",
        ));
    }
    files.create_store()?;
    files.create_new(PENDING, &reservation.encode())
}

/// Managed `ReadReservation`.
pub fn read_reservation(files: &impl Files, operation: OperationId) -> io::Result<Reservation> {
    Reservation::decode(&files.read(PENDING, MAXIMUM_BYTES)?, operation)
}

/// Managed `Finish`: the matching reservation becomes its completed receipt.
pub fn finish(files: &impl Files, operation: OperationId) -> io::Result<()> {
    read_reservation(files, operation)?;
    files.rename(
        PENDING,
        &std::format!("{}.completed.json", operation.compact()),
    )
}

/// Managed `ReadOwnerResult`: the owner's durable terminal status for
/// `operation`, at most [`MAXIMUM_BYTES`], decoded as the Service decodes a
/// live status (`guardian::Snapshot::decode`) after a UTF-8 byte order
/// mark, which a stream read skips. It must name `operation`, and the
/// decode refuses a claimed owner exit.
pub fn read_owner_result(files: &impl Files, operation: OperationId) -> io::Result<Snapshot> {
    let bytes = files.read_owner_result(operation, MAXIMUM_BYTES)?;
    if bytes.is_empty() || bytes.len() > MAXIMUM_BYTES {
        return Err(invalid("Invalid owner result size."));
    }
    let body = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let result = Snapshot::decode(body)?;
    if result.operation != operation {
        return Err(invalid("Owner result identity is invalid."));
    }
    Ok(result)
}

/// Managed `AbandonBeforeLaunch`: the matching reservation becomes its
/// not-started receipt.
pub fn abandon_before_launch(files: &impl Files, operation: OperationId) -> io::Result<()> {
    read_reservation(files, operation)?;
    files.rename(
        PENDING,
        &std::format!("{}.not-started.json", operation.compact()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operation_ids_take_only_the_hyphenated_form() {
        let text = "0f8fad5b-d9cb-469f-a165-70867728950e";
        let id = OperationId::parse(text).unwrap();
        assert_eq!(id.hyphenated(), text);
        assert_eq!(id.compact(), "0f8fad5bd9cb469fa16570867728950e");
        assert_eq!(OperationId::parse(&text.to_uppercase()), Some(id));
        for refused in [
            "0f8fad5bd9cb469fa16570867728950e",
            "{0f8fad5b-d9cb-469f-a165-70867728950e}",
            "0f8fad5b-d9cb-469f-a165-70867728950g",
            "0f8fad5b+d9cb-469f-a165-70867728950e",
            "",
        ] {
            assert_eq!(OperationId::parse(refused), None, "{refused}");
        }
    }
}
