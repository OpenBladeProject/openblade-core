//! Scripted values only: no test opens a HID collection or issues an IOCTL.
use super::*;

struct Request([u8; 4]);

impl FeatureReport<4> for Request {
    fn feature_report(&self) -> [u8; 4] {
        self.0
    }
}

fn buffer<const N: usize>(operation: &FeatureOperation<N>) -> [u8; N] {
    // SAFETY: The operation was never issued, so Win32 never acquired it.
    unsafe { *operation.storage().buffer.get() }
}

#[test]
fn a_set_carries_its_requests_encoded_report_and_a_get_a_zeroed_buffer() {
    let set = FeatureOperation::set(&Request([0, 7, 0x8c, 1])).unwrap();
    assert!(set.sending && !set.outstanding && !set.synchronous && !set.cancel_requested);
    assert_eq!(buffer(&set), [0, 7, 0x8c, 1]);

    let get = FeatureOperation::<4>::get().unwrap();
    assert!(!get.sending && !get.outstanding);
    assert_eq!(buffer(&get), [0; 4]);
}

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
fn the_transport_keeps_the_services_pacing() {
    assert_eq!(SETTLE, Duration::from_millis(30));
    assert_eq!(POLL, Duration::from_millis(5));
}
