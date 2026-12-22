use super::*;
use crate::cooling_pad::pad_model::{Handle, Trouble};
use openblade_protocol::cooling_pad::{DeviceMode, FanOwner, LightingProfile};
use std::cell::Cell;

const SET: (u8, u8) = (0x00, 0x04);

fn set() -> Command {
    Command::device_mode_set(DeviceMode::Driver)
}

fn yes() -> bool {
    true
}

#[test]
fn a_setter_checks_the_guard_and_then_its_admission_directly_before_the_set() {
    let pad = Handle::default();
    let order = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (guarded, sent) = (order.clone(), order.clone());
    pad.pad().hook = Some(Box::new(move |_| sent.lock().unwrap().push("set")));
    let mut session = Exchange::new(
        // The model's own transport under a guard this test watches.
        pad.exchange().io,
        move || {
            guarded.lock().unwrap().push("guard");
            Guard::Clear
        },
    );
    let admitted = || {
        order.lock().unwrap().push("admission");
        true
    };
    session
        .execute(&set(), Some(&admitted), false, &Cancel::default())
        .unwrap();
    assert_eq!(*order.lock().unwrap(), ["guard", "admission", "set"]);
}

#[test]
fn a_refused_guard_or_admission_submits_nothing_and_keeps_the_session() {
    let pad = Handle::default();
    let mut session = pad.exchange();
    let asked = Cell::new(0);
    let admission = || {
        asked.set(asked.get() + 1);
        false
    };
    for (guard, kind) in [
        (Guard::Conflict, Kind::ConflictBlocked),
        (Guard::DetectionFailed, Kind::ConflictDetectionFailed),
        (Guard::Clear, Kind::ConflictBlocked),
    ] {
        pad.pad().guard = guard;
        let refused = session
            .execute(&set(), Some(&admission), false, &Cancel::default())
            .unwrap_err();
        assert_eq!(refused.kind, kind);
        assert!(session.healthy());
    }
    // Only a clear guard asks the caller.
    assert_eq!(asked.get(), 1);
    assert_eq!(pad.pad().commands, 0);
}

#[test]
fn a_read_checks_the_guard_too() {
    let pad = Handle::default();
    pad.pad().guard = Guard::Conflict;
    let refused = pad
        .exchange()
        .execute(&Command::target_query(), None, false, &Cancel::default())
        .unwrap_err();
    assert_eq!(refused.kind, Kind::ConflictBlocked);
    assert_eq!(pad.pad().commands, 0);
}

#[test]
fn anything_wrong_from_the_set_on_ends_the_session() {
    for (trouble, message) in [
        (
            Trouble::SetRefused,
            "Cooling-pad operation failed: NativeIoFailure (00/04, SetSubmit, Win32 31).",
        ),
        (
            Trouble::SetLost,
            "Cooling-pad operation failed: Timeout (00/04, SetCompletion).",
        ),
        (
            Trouble::GetLost,
            "Cooling-pad operation failed: Timeout (00/04, GetCompletion).",
        ),
        (
            Trouble::Rejected,
            "Cooling-pad operation failed: ProtocolFailure (00/04, ProtocolValidation, Status).",
        ),
    ] {
        let pad = Handle::default();
        pad.pad().fail(SET, 0, trouble);
        let mut session = pad.exchange();
        let refused = session
            .execute(&set(), Some(&yes), false, &Cancel::default())
            .unwrap_err();
        assert_eq!(refused.describe(&set()), message);
        assert!(!session.healthy());
        let commands = pad.pad().commands;
        let again = session
            .execute(&Command::target_query(), None, false, &Cancel::default())
            .unwrap_err();
        assert_eq!(again.kind, Kind::Poisoned);
        assert_eq!(pad.pad().commands, commands);
    }
}

/// A transport with one fixed reply.
struct Reply(usize, [u8; REPORT]);

impl FeatureIo for Reply {
    fn set(&mut self, _: &RazerReport, _: Instant) -> End<()> {
        End::Done(())
    }
    fn get(&mut self, _: Instant) -> End<(usize, [u8; REPORT])> {
        End::Done((self.0, self.1))
    }
    fn settle(&mut self, duration: Duration) {
        assert_eq!(duration, Duration::from_millis(30));
    }
}

fn answer(command: &Command, length: usize, report: impl FnOnce(&mut [u8; REPORT])) -> Refusal {
    let mut reply = [0; REPORT];
    let wire = command.request().encode();
    let valid = RazerReport::create(wire[1], wire[6], wire[7], &[0, 0]).unwrap();
    reply[1..].copy_from_slice(&valid.encode());
    reply[1] = 2;
    report(&mut reply);
    let mut session = Exchange::new(Reply(length, reply), || Guard::Clear);
    let ended = session.execute(command, None, false, &Cancel::default());
    match ended {
        Ok(_) => Refusal::new(Kind::Disposed),
        Err(refused) => {
            assert!(!session.healthy());
            refused
        }
    }
}

#[test]
fn a_reply_is_accepted_whole_or_without_its_zero_report_id_only() {
    let mode = Command::device_mode_query();
    let accepted = Refusal::new(Kind::Disposed);
    assert_eq!(answer(&mode, REPORT, |_| {}), accepted);
    assert_eq!(answer(&mode, REPORT - 1, |_| {}), accepted);
    for length in [0, REPORT - 2, REPORT + 1] {
        let refused = answer(&mode, length, |_| {});
        assert_eq!(refused.kind, Kind::NativeIoFailure, "{length}");
    }
    let refused = answer(&mode, REPORT, |reply| reply[0] = 1);
    assert_eq!(
        refused.describe(&mode),
        "Cooling-pad operation failed: ProtocolFailure (00/84, ProtocolValidation, ReportId)."
    );
}

#[test]
fn a_rejected_reply_keeps_its_bounded_bytes_and_the_mode_query_its_status() {
    let mode = Command::device_mode_query();
    let refused = answer(&mode, REPORT, |reply| reply[1] = 5);
    assert_eq!(
        refused.describe(&mode),
        "Cooling-pad operation failed: ProtocolFailure (00/84, ProtocolValidation, Status, status 0x05)."
    );
    let fan = Command::fan_query(FanOwner::Synapse);
    let refused = answer(&fan, REPORT, |_| {});
    assert_eq!(
        refused.describe(&fan),
        "Cooling-pad operation failed: ProtocolFailure (0D/90, ProtocolValidation, PayloadValidator, payload 00 00)."
    );
    let effect = Command::effect_query(LightingProfile::Stored);
    let refused = answer(&effect, REPORT, |reply| {
        reply[6] = 20;
        reply[9..29].fill(0xAB);
        let checksum = openblade_protocol::calculate_checksum(&reply[1..]).unwrap();
        reply[89] = checksum;
    });
    assert!(
        refused
            .describe(&effect)
            .ends_with(&format!("payload {} ...).", ["AB"; 16].join(" "))),
        "{refused:?}"
    );
}

#[test]
fn cancellation_before_the_set_keeps_the_session_and_after_it_ends_it() {
    let pad = Handle::default();
    let mut session = pad.exchange();
    let cancel = Cancel::default();
    cancel.request();
    let refused = session
        .execute(&set(), Some(&yes), false, &cancel)
        .unwrap_err();
    assert_eq!(refused.kind, Kind::Canceled);
    assert!(session.healthy() && pad.pad().commands == 0);

    let cancel = Cancel::default();
    let stop = cancel.clone();
    pad.pad().hook = Some(Box::new(move |_| stop.request()));
    let refused = session
        .execute(&set(), Some(&yes), false, &cancel)
        .unwrap_err();
    assert_eq!(refused.kind, Kind::Canceled);
    assert!(!session.healthy());
    assert_eq!(pad.pad().writes, [SET]);
}

#[test]
fn a_frame_ends_with_its_completed_set() {
    let pad = Handle::default();
    pad.pad().fail((0x0F, 0x03), 0, Trouble::GetLost);
    let mut session = pad.exchange();
    let frame = Command::frame_set(&[[1, 2, 3]; 18]);
    let done = session.execute(&frame, Some(&yes), true, &Cancel::default());
    assert_eq!(done, Ok(None));
    assert!(session.healthy());
}
