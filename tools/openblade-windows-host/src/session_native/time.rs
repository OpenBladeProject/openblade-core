//! UTC instants as .NET `DateTime` ticks (100 ns since 0001-01-01), with the
//! text forms the managed status files and ownership journals use, and the
//! Windows clock (`system`) and boot identity (`boot`).
use std::fmt::Write as _;

#[cfg(any(
    feature = "agent-function-row-v1",
    feature = "agent-snap-tap-windows-v1"
))]
mod boot;
mod system;

#[cfg(any(
    feature = "agent-function-row-v1",
    feature = "agent-snap-tap-windows-v1"
))]
pub(super) use boot::boot_identity;
pub(super) use system::now;

/// A UTC instant in .NET ticks.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Ticks(pub(super) i64);

const PER_SECOND: i64 = 10_000_000;
const PER_DAY: i64 = 86_400 * PER_SECOND;
/// Days from 0001-01-01 to 1970-01-01.
const UNIX_EPOCH_DAYS: i64 = 719_162;
/// `DateTime.MaxValue.Ticks`.
const MAXIMUM: i64 = 3_155_378_975_999_999_999;
/// FILETIME ticks (since 1601) to .NET ticks.
const FILETIME_OFFSET: i64 = 504_911_232_000_000_000;

impl Ticks {
    pub(super) const UNIX_EPOCH: Self = Self(UNIX_EPOCH_DAYS * PER_DAY);
    pub(super) const MINUTE: i64 = 60 * PER_SECOND;

    pub(super) fn from_filetime(filetime: u64) -> Option<Self> {
        i64::try_from(filetime)
            .ok()
            .and_then(|ticks| ticks.checked_add(FILETIME_OFFSET))
            .filter(|ticks| *ticks <= MAXIMUM)
            .map(Self)
    }

    pub(super) fn plus(self, ticks: i64) -> Self {
        Self(self.0.saturating_add(ticks))
    }

    /// STJ's `DateTimeOffset` text at offset zero: seven fraction digits with
    /// trailing zeros removed, none when the fraction is zero, then `+00:00`.
    pub(super) fn offset_text(self) -> String {
        let mut text = self.date_time();
        let fraction = self.0.rem_euclid(PER_SECOND);
        if fraction != 0 {
            let digits = format!("{fraction:07}");
            text.push('.');
            text.push_str(digits.trim_end_matches('0'));
        }
        text.push_str("+00:00");
        text
    }

    /// `DateTime.ToString("O")` of a UTC time: seven fraction digits and `Z`.
    pub(super) fn round_trip_text(self) -> String {
        let mut text = self.date_time();
        let _ = write!(text, ".{:07}Z", self.0.rem_euclid(PER_SECOND));
        text
    }

    fn date_time(self) -> String {
        let days = self.0.div_euclid(PER_DAY);
        let seconds = self.0.rem_euclid(PER_DAY) / PER_SECOND;
        let (year, month, day) = civil_from_days(days - UNIX_EPOCH_DAYS);
        format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    }
}

/// Managed's boot identity of the boot FILETIME: WMI `LastBootUpTime`
/// carries microseconds, which `ManagementDateTimeConverter.ToDateTime`,
/// `ToUniversalTime` and `ToString("O")` write with a zero seventh digit.
fn boot_identity_text(filetime: u64) -> Option<String> {
    let ticks = Ticks::from_filetime(filetime)?;
    Some(Ticks(ticks.0 - ticks.0 % 10).round_trip_text())
}

/// `DateTime.TryParseExact(value, "O", RoundtripKind)` with a UTC kind: only
/// `yyyy-MM-ddTHH:mm:ss.fffffffZ`.
pub(super) fn parse_round_trip_utc(text: &str) -> Option<Ticks> {
    let (body, fraction) = text.strip_suffix('Z')?.split_at_checked(19)?;
    let fraction = fraction.strip_prefix('.')?;
    if fraction.len() != 7 || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let base = date_time(body)?;
    Some(Ticks(base + fraction.parse::<i64>().ok()?))
}

/// Managed `TryBoot` of the ownership journals: round-trip UTC text from the
/// Unix epoch to a minute after `now`.
pub(super) fn parse_boot(text: Option<&str>, now: Ticks) -> Option<Ticks> {
    parse_round_trip_utc(text?)
        .filter(|boot| *boot >= Ticks::UNIX_EPOCH && *boot <= now.plus(Ticks::MINUTE))
}
/// The ISO 8601 `DateTimeOffset` forms STJ reads that carry an offset:
/// `yyyy-MM-ddTHH:mm:ss`, an optional fraction of one to seven digits, then
/// `Z` or `+hh:mm`/`-hh:mm`. The instant is returned in UTC. A time without an
/// offset binds as local time in managed and is refused here.
pub(super) fn parse_offset(text: &str) -> Option<Ticks> {
    let (body, rest) = text.split_at_checked(19)?;
    let base = date_time(body)?;
    let (fraction, offset) = match rest.strip_prefix('.') {
        Some(rest) => {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            if !(1..=7).contains(&digits) {
                return None;
            }
            let value: i64 = rest[..digits].parse().ok()?;
            (value * 10_i64.pow(7 - digits as u32), &rest[digits..])
        }
        None => (0, rest),
    };
    let offset = match offset {
        "Z" => 0,
        _ => {
            let (sign, offset) = match offset.as_bytes().first()? {
                b'+' => (1, &offset[1..]),
                b'-' => (-1, &offset[1..]),
                _ => return None,
            };
            let (hours, minutes) = offset.split_once(':')?;
            if hours.len() != 2 || minutes.len() != 2 {
                return None;
            }
            let hours: i64 = digits(hours)?;
            let minutes: i64 = digits(minutes)?;
            if hours > 14 || minutes > 59 || (hours == 14 && minutes != 0) {
                return None;
            }
            sign * (hours * 60 + minutes) * Ticks::MINUTE
        }
    };
    let utc = base + fraction - offset;
    (0..=MAXIMUM).contains(&utc).then_some(Ticks(utc))
}

/// `yyyy-MM-ddTHH:mm:ss` as ticks.
fn date_time(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() != 19
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let year: i64 = digits(&text[0..4])?;
    let month: i64 = digits(&text[5..7])?;
    let day: i64 = digits(&text[8..10])?;
    let hour: i64 = digits(&text[11..13])?;
    let minute: i64 = digits(&text[14..16])?;
    let second: i64 = digits(&text[17..19])?;
    if year == 0
        || !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let days = days_from_civil(year, month, day) + UNIX_EPOCH_DAYS;
    Some(days * PER_DAY + ((hour * 60 + minute) * 60 + second) * PER_SECOND)
}

fn digits(text: &str) -> Option<i64> {
    text.bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| text.parse().ok())
        .flatten()
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Howard Hinnant's `days_from_civil`: days since 1970-01-01.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year.rem_euclid(400);
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Howard Hinnant's `civil_from_days`.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

#[cfg(test)]
mod tests {
    use super::boot_identity_text;

    /// Managed `ReadBootIdentity` writes `20260101123456.123456+000` as
    /// `2026-01-01T12:34:56.1234560Z` (computed with the System.Management
    /// 10.0.0 converter); the boot FILETIME of that instant plus a seventh
    /// digit truncates to it.
    #[test]
    fn the_boot_identity_keeps_microseconds_as_managed() {
        assert_eq!(
            boot_identity_text(134_117_444_961_234_567).as_deref(),
            Some("2026-01-01T12:34:56.1234560Z")
        );
        assert_eq!(
            boot_identity_text(134_117_444_961_234_560).as_deref(),
            Some("2026-01-01T12:34:56.1234560Z")
        );
        assert_eq!(boot_identity_text(u64::MAX), None);
    }
}
