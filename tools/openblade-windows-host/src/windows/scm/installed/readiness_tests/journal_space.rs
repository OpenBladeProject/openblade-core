//! The space of the active journal, for the cases that run near its end
//! (`thermal_storage::RETURN_RESERVE`, `EXIT_RESERVE`).
use super::*;
use crate::thermal_history::SEGMENT;

const JOURNAL: &str = "thermal-mutation.journal";

/// Settled journal rows of `length` bytes. They are wide, padded with spaces,
/// so a debug build reads a nearly full segment fast enough for the deadlines.
pub(super) fn settled_rows(length: usize) -> Vec<u8> {
    let intent = format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(b"null"));
    let count = 2 * (length / 16_000).max(1);
    let mut rows = Vec::with_capacity(length);
    for n in 0..count {
        let request = format!("aaaaaaaa-bbbb-cccc-dddd-{:012}", 100_000 + n / 2);
        let progress = [0, 6][n % 2];
        let row = json!({"request":request,"owner":"7".repeat(64),"user_sid":SID,"caller_pid":44,"session":7,"requested":null,"destination":1,"intent":intent,"progress":progress});
        rows.extend(serde_json::to_vec(&row).unwrap());
        rows.resize(length * (n + 1) / count - 1, b' ');
        rows.push(b'\n');
    }
    assert_eq!(rows.len(), length);
    rows
}
pub(super) fn used(rig: &Rig) -> usize {
    rig.files.read(JOURNAL).unwrap().unwrap().len()
}
pub(super) fn left(rig: &Rig) -> usize {
    SEGMENT - used(rig)
}
pub(super) fn rolled(rig: &Rig) -> bool {
    let bytes = rig.files.bytes.lock().unwrap();
    bytes.contains_key("retained-segment")
}
/// The space the last accepted reservation asked for.
pub(super) fn reservation(rig: &Rig) -> usize {
    rig.files.last_reservation.load(Ordering::Acquire)
}
/// Runs `act` at the `at`th adapter reading from now.
pub(super) fn at_power_read(rig: &Rig, at: usize, act: impl Fn(&Custody) + Send + Sync + 'static) {
    let custody = Arc::downgrade(&rig.custody);
    let mut state = rig.port.state.lock().unwrap();
    let read = state.power_reads + at;
    state.on_power = Some(Arc::new(move |reads| {
        if reads == read {
            act(&custody.upgrade().unwrap());
        }
    }));
}
/// Sends `back`, a return of held fans that a controller arriving before its
/// first setter stops. Whether it left rows.
pub(super) async fn stopped_return(rig: &Rig, back: Value) -> bool {
    let before = (used(rig), writes(rig));
    at_power_read(rig, 2, |custody| {
        custody.controller.store(true, Ordering::Release);
    });
    let reply = rig.request(back).await;
    rig.custody.controller.store(false, Ordering::Release);
    rig.port.state.lock().unwrap().on_power = None;
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    assert_eq!(writes(rig), before.1, "{reply}");
    used(rig) > before.0
}
