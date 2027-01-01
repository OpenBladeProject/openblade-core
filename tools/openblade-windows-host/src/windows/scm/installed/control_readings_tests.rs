//! The getters' cadence alone, for the getters this composition publishes.
use super::*;

const ADMITTED: ReadAdmission = ReadAdmission {
    lifecycle: 1,
    generation: [7; 32],
};
const NEXT: ReadAdmission = ReadAdmission {
    lifecycle: 2,
    ..ADMITTED
};

fn controls() -> Vec<Control> {
    Control::ALL
        .into_iter()
        .filter(|control| PUBLISHED & control.bit() != 0)
        .collect()
}
fn mask(queries: &Option<ControlQueries>) -> u8 {
    queries.as_ref().map_or(0, |queries| {
        Control::ALL
            .into_iter()
            .filter(|control| queries.wants(*control))
            .fold(0, |mask, control| mask | control.bit())
    })
}
/// The result of a job whose getters read `read` of each control.
fn reads(read: impl Fn(Control) -> ControlRead) -> ControlReads {
    ControlReads::for_tests(Control::ALL.map(read))
}
fn send(queries: &Option<ControlQueries>) {
    let queries = queries.as_ref().unwrap();
    for control in Control::ALL {
        if queries.wants(control) {
            queries.sent_for_tests(control);
        }
    }
}

/// One accepted job at `now` that answered everything it asked: the mask it
/// asked for.
fn answered(cadence: &Cadence, admission: ReadAdmission, now: Instant, observing: bool) -> u8 {
    let queries = cadence.query(admission, now, observing);
    let asked = mask(&queries);
    if asked != 0 {
        send(&queries);
    }
    let all = reads(|control| {
        if asked & control.bit() == 0 {
            ControlRead::NotSent
        } else {
            ControlRead::Confirmed(ControlValue::BatteryPolicy(0xd0))
        }
    });
    cadence.settle(Some(&all), now);
    cadence.accept(admission, &all, now);
    asked
}

/// Any job of a new admission asks for everything; an observation asks again
/// once the interval has passed, and the Service's own reads do not.
#[test]
fn a_getter_is_due_with_a_new_admission_and_every_interval_a_client_observes() {
    let cadence = Cadence::default();
    let start = Instant::now();
    let tick = Duration::from_millis(1);
    assert_ne!(PUBLISHED, 0);
    // The Service's own first read, with no client.
    assert_eq!(answered(&cadence, ADMITTED, start, false), PUBLISHED);
    let early = start + INTERVAL - tick;
    assert_eq!(answered(&cadence, ADMITTED, early, true), 0);
    let due = start + INTERVAL;
    assert_eq!(answered(&cadence, ADMITTED, due, false), 0);
    assert_eq!(answered(&cadence, ADMITTED, due, true), PUBLISHED);
    assert_eq!(answered(&cadence, ADMITTED, due + tick, true), 0);
    assert_eq!(answered(&cadence, NEXT, due + tick, false), PUBLISHED);
}

/// An exchange that did not complete doubles that getter's pause and ends it
/// after six in a row, while another getter keeps its interval. A new
/// admission asks for both again.
#[test]
fn an_incomplete_getter_backs_off_alone_and_ends_for_its_admission() {
    let cadence = Cadence::default();
    let failing = controls()[0];
    let start = Instant::now();
    let mut asked = Vec::new();
    for second in 0..3600 {
        let now = start + Duration::from_secs(second);
        let queries = cadence.query(ADMITTED, now, true);
        let wanted = mask(&queries);
        if wanted == 0 {
            continue;
        }
        send(&queries);
        if wanted & failing.bit() != 0 {
            asked.push(second);
        }
        let result = reads(|control| match wanted & control.bit() {
            0 => ControlRead::NotSent,
            _ if control == failing => ControlRead::Unconfirmed,
            _ => ControlRead::Refused,
        });
        cadence.settle(Some(&result), now);
        cadence.accept(ADMITTED, &result, now);
        let others = PUBLISHED & !failing.bit();
        let due = if second % 10 == 0 { others } else { 0 };
        assert_eq!(wanted & others, due, "{second}");
    }
    assert_eq!(asked, [0, 10, 30, 70, 150, 310]);
    let later = start + Duration::from_secs(3600);
    assert_eq!(mask(&cadence.query(NEXT, later, true)), PUBLISHED);
}

/// An answer ends the count of failures.
#[test]
fn an_answer_ends_the_back_off() {
    let cadence = Cadence::default();
    let mut now = Instant::now();
    for _ in 0..FAILURES - 1 {
        now += Duration::from_secs(600);
        let queries = cadence.query(ADMITTED, now, true);
        send(&queries);
        cadence.settle(None, now);
    }
    now += Duration::from_secs(600);
    assert_eq!(answered(&cadence, ADMITTED, now, true), PUBLISHED);
    now += INTERVAL;
    let queries = cadence.query(ADMITTED, now, true);
    send(&queries);
    cadence.settle(None, now);
    assert_eq!(
        mask(&cadence.query(ADMITTED, now + INTERVAL, true)),
        PUBLISHED
    );
}

/// A getter that was not sent stays due at once, and one whose reading was
/// not accepted is asked for again.
#[test]
fn only_an_accepted_answer_moves_a_getter_on() {
    let cadence = Cadence::default();
    let now = Instant::now();
    assert_eq!(mask(&cadence.query(ADMITTED, now, true)), PUBLISHED);
    cadence.settle(Some(&ControlReads::default()), now);
    let queries = cadence.query(ADMITTED, now, true);
    assert_eq!(mask(&queries), PUBLISHED);
    send(&queries);
    // Answered, but the observation was superseded: `accept` never ran.
    cadence.settle(Some(&reads(|_| ControlRead::Refused)), now);
    assert_eq!(mask(&cadence.query(ADMITTED, now, false)), PUBLISHED);
}

/// An observation dropped after a SET waits out the interval for what it sent
/// and asks for the rest at once.
#[test]
fn a_dropped_observation_keeps_what_it_sent_from_going_out_again() {
    let cadence = Cadence::default();
    let now = Instant::now();
    let sent = controls()[0];
    cadence
        .query(ADMITTED, now, true)
        .unwrap()
        .sent_for_tests(sent);
    let rest = PUBLISHED & !sent.bit();
    assert_eq!(mask(&cadence.query(ADMITTED, now, true)), rest);
    let later = now + INTERVAL;
    assert_eq!(mask(&cadence.query(ADMITTED, later, true)), PUBLISHED);
    assert_eq!(mask(&cadence.query(ADMITTED, later, true)), PUBLISHED);
}
