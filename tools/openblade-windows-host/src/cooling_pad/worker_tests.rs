use super::*;
use crate::cooling_pad::{
    pad_model::{Disk, Handle, OTHER, USER},
    store::Store,
};
use openblade_domain::{cooling_pad::FanMode, fan_curve::Temperatures};
use std::{
    rc::Rc,
    sync::mpsc as channel,
    time::{Duration, Instant},
};

fn worker(pad: &Handle) -> Worker {
    let pad = pad.clone();
    Worker::start(Arc::default(), move |shared| {
        Runtime::new(
            pad,
            Store::new(Box::new(Disk::default())),
            Box::new(|_, _, _| Temperatures::default()),
            Box::new(|| None),
            Rc::new(|| 0),
            shared,
        )
    })
    .unwrap()
}

fn yes() -> Authority {
    Arc::new(|| true)
}

fn apply(rpm: i32) -> Operation {
    Operation::Apply {
        user: USER.to_owned(),
        settings: Settings {
            fan_mode: FanMode::Fixed,
            fixed_rpm: rpm,
            ..Settings::default()
        },
        admission: yes(),
        continued: yes(),
        profile: None,
    }
}

fn block_on<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(future)
}

fn wait(until: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !until() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Holds the thread inside its first fan write until the sender is dropped.
fn hold(pad: &Handle) -> (channel::Sender<()>, channel::Receiver<()>) {
    let (release, held) = channel::channel::<()>();
    let (entered, entries) = channel::channel();
    let mut first = true;
    pad.pad().hook = Some(Box::new(move |code| {
        if code == (0x0D, 0x10) && std::mem::take(&mut first) {
            entered.send(()).unwrap();
            let _ = held.recv();
        }
    }));
    (release, entries)
}

#[test]
fn operations_run_in_the_order_they_were_queued() {
    let pad = Handle::default();
    let mut worker = worker(&pad);
    let (release, entered) = hold(&pad);
    let first = worker.submit(apply(900), Cancel::default());
    entered.recv().unwrap();
    let second = worker.submit(apply(1000), Cancel::default());
    let handback = Operation::Release {
        user: None,
        admission: yes(),
    };
    let last = worker.submit(handback, Cancel::default());
    drop(release);
    block_on(async {
        for pending in [last, second, first] {
            let reply = pending.reply().await.unwrap().unwrap();
            assert_eq!(reply.outcome, super::super::runtime::Outcome::Applied);
        }
    });
    let writes = pad.pad().writes.clone();
    assert_eq!(
        writes,
        [(0x0D, 0x10), (0x0D, 0x10), (0x0D, 0x10), (0x0D, 0x01)]
    );
    assert_eq!(pad.pad().fans[1], [1, 20]);
    worker.stop();
    wait(|| worker.ended());
}

#[test]
fn stop_can_restore_after_an_operation_whose_caller_has_gone() {
    let pad = Handle::default();
    let worker = worker(&pad);
    let (release, entered) = hold(&pad);
    let pending = worker.submit(apply(900), Cancel::default());
    entered.recv().unwrap();
    // Stop: the connection has gone, control ends, and the handback follows
    // the write in progress.
    drop(pending);
    worker.shared().revoke_until_next_start();
    let handback = Operation::Release {
        user: None,
        admission: yes(),
    };
    let handback = worker.submit(handback, Cancel::default());
    drop(release);
    let reply = block_on(handback.reply()).unwrap().unwrap();
    assert_eq!(reply.outcome, super::super::runtime::Outcome::Applied);
    assert!(!worker.shared().retains_ownership());
    // The fan record that ran before and its speed, after the 900 RPM.
    assert_eq!(pad.pad().writes, [(0x0D, 0x10), (0x0D, 0x10), (0x0D, 0x01)]);
}

#[test]
fn a_canceled_write_stays_paused_until_a_read() {
    let pad = Handle::default();
    let worker = worker(&pad);
    let (release, entered) = hold(&pad);
    let cancel = Cancel::default();
    let pending = worker.submit(apply(900), cancel.clone());
    entered.recv().unwrap();
    cancel.request();
    drop(release);
    let reply = block_on(pending.reply()).unwrap().unwrap();
    assert_eq!(reply.outcome, super::super::runtime::Outcome::Failed);
    assert!(worker.shared().status().writes_paused);
    let user = USER.to_owned();
    let read = worker.submit(Operation::Read { user }, Cancel::default());
    assert!(block_on(read.reply()).unwrap().is_some());
}

#[test]
fn a_stopped_worker_accepts_nothing_and_closes_the_pad() {
    let pad = Handle::default();
    let mut worker = worker(&pad);
    block_on(worker.submit(apply(900), Cancel::default()).reply()).unwrap();
    assert!(worker.shared().status().active);
    worker.stop();
    assert!(!worker.shared().status().active);
    let late = worker.submit(apply(1000), Cancel::default());
    assert_eq!(block_on(late.reply()), Err(stopped()));
    wait(|| worker.ended());
    assert_eq!(pad.pad().writes, [(0x0D, 0x10)]);
}

#[test]
fn a_full_queue_refuses_instead_of_growing() {
    let pad = Handle::default();
    let worker = worker(&pad);
    let (release, entered) = hold(&pad);
    let first = worker.submit(apply(900), Cancel::default());
    entered.recv().unwrap();
    let queued: Vec<Pending> = (0..QUEUE + 1)
        .map(|_| {
            let user = USER.to_owned();
            worker.submit(Operation::SetUser(user), Cancel::default())
        })
        .collect();
    drop(release);
    block_on(async {
        first.reply().await.unwrap();
        let mut refused = Vec::new();
        for pending in queued {
            refused.extend(pending.reply().await.err());
        }
        assert_eq!(refused, [busy()]);
    });
}

/// Panics once, at the next set of `code`: the hook ends with its panic.
fn panic_at(pad: &Handle, code: (u8, u8)) {
    pad.pad().hook = Some(Box::new(move |at| assert_ne!(at, code, "a test's panic")));
}

#[test]
fn a_session_that_panicked_is_not_used_again() {
    let pad = Handle::default();
    let worker = worker(&pad);
    panic_at(&pad, (0x0D, 0x90));
    let user = USER.to_owned();
    let read = worker.submit(Operation::Read { user }, Cancel::default());
    assert!(block_on(read.reply()).is_err());
    // Nothing is retained, so another user needs no read.
    let user = OTHER.to_owned();
    block_on(
        worker
            .submit(Operation::SetUser(user), Cancel::default())
            .reply(),
    )
    .unwrap();
    let mut next = apply(900);
    if let Operation::Apply { user, .. } = &mut next {
        *user = OTHER.to_owned();
    }
    let reply = block_on(worker.submit(next, Cancel::default()).reply());
    let reply = reply.unwrap().unwrap();
    assert_eq!(reply.outcome, super::super::runtime::Outcome::Applied);
    assert_eq!(pad.pad().opened, 2);
}

#[test]
fn a_panic_ends_control_and_waits_for_a_read() {
    let pad = Handle::default();
    let worker = worker(&pad);
    block_on(worker.submit(apply(900), Cancel::default()).reply()).unwrap();
    panic_at(&pad, (0x0D, 0x10));
    let fault = block_on(worker.submit(apply(1000), Cancel::default()).reply()).unwrap_err();
    assert!(matches!(fault, Fault::Operation { unknown: true, .. }));
    let status = worker.shared().status();
    assert!(!status.active && status.recovery_required && status.writes_paused);
    assert_eq!(status.message, fault.message());
    // Nothing was sent after the panic, and nothing is until a read.
    let handback = || Operation::Release {
        user: None,
        admission: yes(),
    };
    for operation in [apply(1100), handback()] {
        let reply = block_on(worker.submit(operation, Cancel::default()).reply());
        let reply = reply.unwrap().unwrap();
        assert_eq!(reply.outcome, super::super::runtime::Outcome::Blocked);
    }
    assert_eq!(pad.pad().writes, [(0x0D, 0x10)]);
    let user = USER.to_owned();
    let read = worker.submit(Operation::Read { user }, Cancel::default());
    block_on(read.reply()).unwrap();
    assert_eq!(pad.pad().opened, 2);
    let reply = block_on(worker.submit(handback(), Cancel::default()).reply());
    let reply = reply.unwrap().unwrap();
    assert_eq!(reply.outcome, super::super::runtime::Outcome::Applied);
    assert!(!worker.shared().retains_ownership());
}
