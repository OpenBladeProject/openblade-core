//! `System.Text.Json` reading a `DateTimeOffset` from a string's decoded text
//! (`JsonHelpers.TryParseAsISO`): `YYYY-MM-DD`, optionally followed by
//! `Thh:mm`, `:ss`, `.` and up to 16 fraction digits, and then by `Z` or a
//! `+hh` or `+hh:mm` offset. `T` and `Z` are upper case. The date must exist,
//! the offset may not exceed 14 hours, and the instant in UTC must lie between
//! the years 1 and 9999.
//!
//! Text without an offset is local time, and managed converts it with the
//! machine's time zone, which only matters within 14 hours of either end of
//! that range. There the read fails here, whatever the zone: the one place the
//! native read can fall back where managed does not.

/// The longest text `TryParseAsISO` reads.
const MAXIMUM_LENGTH: usize = 42;
const MAXIMUM_FRACTION_DIGITS: usize = 16;
const TICKS_PER_SECOND: i64 = 10_000_000;
const TICKS_PER_MINUTE: i64 = 60 * TICKS_PER_SECOND;
const TICKS_PER_DAY: i64 = 24 * 60 * TICKS_PER_MINUTE;
/// `DateTime.MaxValue.Ticks`: the end of 9999-12-31.
const MAXIMUM_TICKS: i64 = 3_155_378_975_999_999_999;
/// The largest offset of any time zone.
const MAXIMUM_OFFSET_TICKS: i64 = 14 * 60 * TICKS_PER_MINUTE;

pub(super) fn is_date_time_offset(text: &str) -> bool {
    parse(text.as_bytes()).is_some()
}

fn parse(text: &[u8]) -> Option<()> {
    if text.len() > MAXIMUM_LENGTH {
        return None;
    }
    let mut cursor = Cursor { text, index: 0 };
    let year = cursor.digits(4)?;
    cursor.byte(b'-')?;
    let month = cursor.digits(2)?;
    cursor.byte(b'-')?;
    let day = cursor.digits(2)?;
    let (mut hour, mut minute, mut second, mut fraction) = (0, 0, 0, 0);
    let mut offset = None;
    if !cursor.done() {
        cursor.byte(b'T')?;
        hour = cursor.digits(2)?;
        cursor.byte(b':')?;
        minute = cursor.digits(2)?;
        if cursor.peek() == Some(b':') {
            cursor.index += 1;
            second = cursor.digits(2)?;
            if cursor.peek() == Some(b'.') {
                cursor.index += 1;
                // A point must be followed by something, a digit or an offset.
                cursor.peek()?;
                let start = cursor.index;
                while cursor.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                    cursor.index += 1;
                }
                let digits = &text[start..cursor.index];
                if digits.len() > MAXIMUM_FRACTION_DIGITS {
                    return None;
                }
                // Ticks are seven digits; managed drops the rest.
                fraction = digits
                    .iter()
                    .chain(std::iter::repeat(&b'0'))
                    .take(7)
                    .fold(0, |ticks, digit| ticks * 10 + i64::from(digit - b'0'));
            }
        }
        offset = cursor.offset()?;
        if !cursor.done() {
            return None;
        }
    }

    if !(1..=12).contains(&month) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    if year < 1 || !(1..=days_in_month(year, month)).contains(&day) {
        return None;
    }
    let local = days_before(year, month, day) * TICKS_PER_DAY
        + i64::from(hour * 60 + minute) * TICKS_PER_MINUTE
        + i64::from(second) * TICKS_PER_SECOND
        + fraction;
    let utc = match offset {
        Some(offset) => local - offset,
        None => {
            // Local time converts within every zone only away from the ends.
            if !(MAXIMUM_OFFSET_TICKS..=MAXIMUM_TICKS - MAXIMUM_OFFSET_TICKS).contains(&local) {
                return None;
            }
            local
        }
    };
    (0..=MAXIMUM_TICKS).contains(&utc).then_some(())
}

struct Cursor<'a> {
    text: &'a [u8],
    index: usize,
}

impl Cursor<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.index).copied()
    }

    fn done(&self) -> bool {
        self.index == self.text.len()
    }

    fn byte(&mut self, expected: u8) -> Option<()> {
        (self.peek()? == expected).then(|| self.index += 1)
    }

    fn digits(&mut self, count: usize) -> Option<u32> {
        let digits = self.text.get(self.index..self.index + count)?;
        if !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        self.index += count;
        Some(
            digits
                .iter()
                .fold(0, |value, digit| value * 10 + u32::from(digit - b'0')),
        )
    }

    /// No offset (`Some(None)`), `Z`, `+hh` or `+hh:mm`, in ticks; `None`
    /// for anything else.
    fn offset(&mut self) -> Option<Option<i64>> {
        let sign = match self.peek() {
            None => return Some(None),
            Some(b'Z') => {
                self.index += 1;
                return Some(Some(0));
            }
            Some(b'+') => 1,
            Some(b'-') => -1,
            Some(_) => return None,
        };
        self.index += 1;
        let hours = self.digits(2)?;
        let minutes = if self.done() {
            0
        } else {
            self.byte(b':')?;
            self.digits(2)?
        };
        if hours > 14 || minutes > 59 || (hours == 14 && minutes != 0) {
            return None;
        }
        Some(Some(
            sign * i64::from(hours * 60 + minutes) * TICKS_PER_MINUTE,
        ))
    }
}

fn is_leap(year: u32) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days from 0001-01-01 to the date.
fn days_before(year: u32, month: u32, day: u32) -> i64 {
    let years = i64::from(year - 1);
    let months: u32 = (1..month).map(|month| days_in_month(year, month)).sum();
    years * 365 + years / 4 - years / 100 + years / 400 + i64::from(months + day - 1)
}

#[cfg(test)]
mod tests {
    use super::is_date_time_offset;

    #[test]
    fn local_time_fails_only_where_a_zone_could_leave_the_range() {
        for (text, expected) in [
            ("0001-01-01", false),
            ("0001-01-01T13:59:59.9999999", false),
            ("0001-01-01T14:00", true),
            ("2026-01-02T03:04:05.5", true),
            ("9999-12-31T09:59:59.9999999", true),
            ("9999-12-31T10:00:00.0000001", false),
            ("9999-12-31", true),
            ("9999-12-31T23:59:59.9999999", false),
        ] {
            assert_eq!(is_date_time_offset(text), expected, "{text}");
        }
    }

    #[test]
    fn an_offset_moves_the_instant_against_the_range() {
        for (text, expected) in [
            ("0001-01-01T00:00:00Z", true),
            ("0001-01-01T00:00:00-14:00", true),
            ("0001-01-01T00:00:00+00:01", false),
            ("9999-12-31T23:59:59.9999999Z", true),
            ("9999-12-31T23:59:59.9999999+00:00", true),
            ("9999-12-31T23:59:59-00:01", false),
            ("9999-12-31T10:00:00+14:00", true),
        ] {
            assert_eq!(is_date_time_offset(text), expected, "{text}");
        }
    }
}
