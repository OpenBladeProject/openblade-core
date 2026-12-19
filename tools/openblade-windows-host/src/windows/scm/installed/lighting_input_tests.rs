//! The pure parts of the host lighting input: the QPC stamp's conversion
//! and the stream's pulse queue.
use super::*;

const HZ: i64 = 10_000_000;

#[test]
fn a_stamp_becomes_an_instant_by_its_age() {
    let now = Instant::now();
    let at = observed_instant(9_000_000, 10_000_000, HZ, now).unwrap();
    assert_eq!(now - at, Duration::from_millis(100));
    // Now itself is age zero.
    assert_eq!(observed_instant(5, 5, HZ, now), Some(now));
}

#[test]
fn a_stamp_the_counter_cannot_have_produced_is_none() {
    let now = Instant::now();
    // In the future, non-positive, or a counter that cannot run.
    assert_eq!(observed_instant(11, 10, HZ, now), None);
    assert_eq!(observed_instant(0, 10, HZ, now), None);
    assert_eq!(observed_instant(-4, 10, HZ, now), None);
    assert_eq!(observed_instant(5, 10, 0, now), None);
    // An age that predates the clock's origin.
    assert_eq!(observed_instant(1, i64::MAX, 1, now), None);
}
