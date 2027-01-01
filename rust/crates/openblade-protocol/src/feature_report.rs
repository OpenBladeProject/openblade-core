//! The HID feature report that carries one 90-byte report on Windows:
//! report ID 0, then the report. Its reply framing and the shared pacing
//! of a getter are platform-neutral; the transport that issues reports is
//! `openblade_platform_windows::control_hid`.
use core::time::Duration;

/// The pause between a getter's set and the get that retrieves its reply.
pub const SETTLE: Duration = Duration::from_millis(30);
/// The interval at which a pending feature report is polled.
pub const POLL: Duration = Duration::from_millis(5);

/// The payload of a report-ID-0 feature reply in an `N`-byte buffer: the
/// HID class driver reports `N - 1` (it omits the ID from its count) or `N`
/// bytes. `None` for any other length or a nonzero report ID.
pub fn report_id_zero_reply<const N: usize>(length: usize, frame: &[u8; N]) -> Option<&[u8]> {
    (N > 0 && (length + 1 == N || length == N) && frame[0] == 0).then(|| &frame[1..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_needs_report_id_zero_and_the_driver_counted_length() {
        let frame = [0, 1, 2, 3];
        assert_eq!(report_id_zero_reply(3, &frame), Some(&frame[1..]));
        assert_eq!(report_id_zero_reply(4, &frame), Some(&frame[1..]));
        for length in [0, 1, 2, 5] {
            assert_eq!(report_id_zero_reply(length, &frame), None, "{length}");
        }
        assert_eq!(report_id_zero_reply(4, &[1, 1, 2, 3]), None);
        assert_eq!(report_id_zero_reply(0, &[0u8; 0]), None);
    }

    #[test]
    fn the_pacing_is_the_services() {
        assert_eq!(SETTLE, Duration::from_millis(30));
        assert_eq!(POLL, Duration::from_millis(5));
    }
}
