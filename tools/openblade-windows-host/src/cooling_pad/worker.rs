//! The one thread that owns the pad's runtime and its HID handle. Callers
//! queue one operation each and await its reply; the queue is bounded and
//! keeps their order, which is managed's serial operation gate. The pad is
//! never touched from the Service's own thread, so a slow accessory holds up
//! neither status nor the laptop.
use super::{
    Cancel, Fault,
    runtime::{Authority, Demand, OutsidePolicy, ProfileIntent, Provider, Reply, Runtime, Shared},
};
use openblade_domain::cooling_pad::Settings;
use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    thread::Builder,
};
use tokio::{
    sync::{
        mpsc::{self, error::TrySendError},
        oneshot,
    },
    time::{Instant, timeout_at},
};

/// Operations waiting for the thread: far more than the Service's own steps
/// and the few requests it lets wait at once.
const QUEUE: usize = 32;

/// The active user's part of one maintenance tick: the saved settings to
/// follow, and the checks they run under.
pub(crate) struct Follow {
    pub(crate) user: String,
    pub(crate) profile: Option<ProfileIntent>,
    pub(crate) admission: Authority,
    pub(crate) continued: Authority,
}

pub(crate) enum Operation {
    Read {
        user: String,
    },
    Apply {
        user: String,
        settings: Settings,
        admission: Authority,
        continued: Authority,
        profile: Option<ProfileIntent>,
    },
    /// The page's Release for `user`, or a service handback without one.
    Release {
        user: Option<String>,
        admission: Authority,
    },
    SetLease(Demand),
    RemoveLease {
        id: [u8; 16],
        client: String,
    },
    /// `MaintainCoolingPadAsync`.
    Maintain {
        admission: Authority,
        policy: OutsidePolicy,
        follow: Option<Follow>,
    },
    /// Loads a user's settings without an operation of theirs.
    SetUser(String),
}

/// The reply of an operation that has none.
const DONE: Result<Option<Reply>, Fault> = Ok(None);

fn run<P: Provider>(
    runtime: &mut Runtime<P>,
    operation: Operation,
    cancel: &Cancel,
) -> Result<Option<Reply>, Fault> {
    match operation {
        Operation::Read { user } => {
            runtime.set_user(&user, cancel)?;
            runtime.read(cancel).map(Some)
        }
        Operation::Apply {
            user,
            settings,
            admission,
            continued,
            profile,
        } => {
            runtime.set_user(&user, cancel)?;
            runtime
                .apply(settings, &*admission, continued, profile, cancel)
                .map(Some)
        }
        Operation::Release { user, admission } => {
            if let Some(user) = &user {
                runtime.set_user(user, cancel)?;
            }
            runtime
                .release(&*admission, user.is_some(), cancel)
                .map(Some)
        }
        Operation::SetLease(demand) => runtime.set_lease(demand, cancel).map(Some),
        Operation::RemoveLease { id, client } => {
            runtime.remove_lease(id, &client, cancel).map(Some)
        }
        Operation::Maintain {
            admission,
            policy,
            follow,
        } => {
            runtime.maintain(&*admission, policy, cancel)?;
            if let Some(follow) = follow {
                runtime.follow(
                    &follow.user,
                    follow.profile,
                    &*follow.admission,
                    &follow.continued,
                    cancel,
                )?;
            }
            DONE
        }
        Operation::SetUser(user) => {
            runtime.set_user(&user, cancel)?;
            DONE
        }
    }
}

/// Runs one operation. The runtime stays valid if it panics, which leaves its
/// state as an uncertain write does.
fn run_guarded<P: Provider>(
    runtime: &mut Runtime<P>,
    operation: Operation,
    cancel: &Cancel,
) -> Result<Option<Reply>, Fault> {
    catch_unwind(AssertUnwindSafe(|| run(runtime, operation, cancel)))
        .unwrap_or_else(|_| Err(runtime.recover_from_panic()))
}

struct Job {
    operation: Operation,
    cancel: Cancel,
    reply: oneshot::Sender<Result<Option<Reply>, Fault>>,
    claimed: Claim,
}

/// Set once, by whichever comes first: the thread that begins the operation,
/// or the caller that no longer waits for it to begin.
type Claim = Arc<AtomicBool>;

/// An operation in progress. Dropping it changes nothing: only Stop drops one,
/// and Stop has ended the admission of every write but its handback's, so the
/// operation ends at its next one. A cancellation there instead would pause
/// writes after a frame that completes, and refuse the handback Stop owes.
pub(crate) struct Pending {
    /// Or why the operation was not queued.
    reply: Result<oneshot::Receiver<Result<Option<Reply>, Fault>>, Fault>,
    claimed: Claim,
}

impl Pending {
    pub(crate) async fn reply(self) -> Result<Option<Reply>, Fault> {
        self.reply?.await.unwrap_or_else(|_| Err(stopped()))
    }

    /// Why the operation was not queued.
    pub(crate) fn refused(&self) -> Option<&Fault> {
        self.reply.as_ref().err()
    }

    /// The reply, awaited until `until` at most. An operation that has not
    /// begun by then never does. One that has goes on, for a cancellation
    /// could leave the pad uncertain.
    pub(crate) async fn reply_by(self, until: Instant) -> Result<Option<Reply>, Fault> {
        let mut reply = self.reply?;
        if let Ok(ended) = timeout_at(until, &mut reply).await {
            return ended.unwrap_or_else(|_| Err(stopped()));
        }
        if !self.claimed.swap(true, SeqCst) {
            return Err(busy());
        }
        // It may have ended just now.
        reply.try_recv().unwrap_or_else(|_| Err(unanswered()))
    }
}

pub(crate) fn busy() -> Fault {
    Fault::refused("Cooling pad control is busy. Try again.")
}

fn stopped() -> Fault {
    Fault::refused("Cooling pad control has stopped.")
}

fn unanswered() -> Fault {
    Fault::uncertain(
        "The cooling pad has not finished this request in time, and it may still take effect. Read its configuration before continuing.",
    )
}

/// The service handback a Stop owes, and its budget.
type Handback = Option<(Operation, Cancel)>;

/// The way to the thread.
struct Lane {
    jobs: mpsc::Sender<Job>,
    /// Beside the queue, so a full one never refuses it.
    handback: oneshot::Sender<Handback>,
}

/// The end of the thread, which has closed the pad's handle.
#[must_use]
pub(crate) struct Ended(Option<oneshot::Receiver<()>>);

impl Ended {
    pub(crate) async fn wait(self) {
        if let Some(ended) = self.0 {
            // Never sent: the thread drops its side last.
            let _ = ended.await;
        }
    }
}

pub(crate) struct Worker {
    /// None once the worker was stopped.
    lane: Option<Lane>,
    shared: Arc<Shared>,
    ended: Option<oneshot::Receiver<()>>,
}

impl Worker {
    /// Starts the thread, which builds the runtime itself: nothing it owns
    /// crosses threads.
    pub(crate) fn start<P: Provider + 'static>(
        shared: Arc<Shared>,
        build: impl FnOnce(Arc<Shared>) -> Runtime<P> + Send + 'static,
    ) -> io::Result<Self> {
        let (jobs, mut queue) = mpsc::channel::<Job>(QUEUE);
        let (handback, mut owed) = oneshot::channel::<Handback>();
        let (running, ended) = oneshot::channel::<()>();
        let owned = shared.clone();
        Builder::new()
            .name("openblade-cooling-pad".to_owned())
            .spawn(move || {
                // Dropped after the runtime and its handle.
                let _running = running;
                let mut runtime = build(owned);
                while let Some(job) = queue.blocking_recv() {
                    // What still waits at Stop does not run. In either case
                    // the caller may have gone.
                    let ended = if queue.is_closed() {
                        Err(stopped())
                    } else if job.claimed.swap(true, SeqCst) {
                        continue;
                    } else {
                        run_guarded(&mut runtime, job.operation, &job.cancel)
                    };
                    let _ = job.reply.send(ended);
                }
                if let Ok(Some((operation, cancel))) = owed.try_recv() {
                    // Its outcome is the saved record: a restoration that did
                    // not run or did not end is owed at the next start.
                    let _ = run_guarded(&mut runtime, operation, &cancel);
                }
                runtime.drain();
            })?;
        Ok(Self {
            lane: Some(Lane { jobs, handback }),
            shared,
            ended: Some(ended),
        })
    }

    #[cfg(test)]
    pub(crate) fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// Queues `operation` at once, so it is in order with the operations
    /// before it whenever its reply is awaited. A full queue refuses it.
    pub(crate) fn submit(&self, operation: Operation, cancel: Cancel) -> Pending {
        let (reply, ended) = oneshot::channel();
        let claimed = Claim::default();
        let job = Job {
            operation,
            cancel,
            reply,
            claimed: claimed.clone(),
        };
        let queued = match &self.lane {
            Some(lane) => lane.jobs.try_send(job).map_err(|refused| match refused {
                TrySendError::Full(_) => busy(),
                TrySendError::Closed(_) => stopped(),
            }),
            None => Err(stopped()),
        };
        Pending {
            reply: queued.map(|()| ended),
            claimed,
        }
    }

    /// How many more operations may wait.
    #[cfg(test)]
    pub(crate) fn room(&self) -> usize {
        self.lane.as_ref().map_or(0, |lane| lane.jobs.capacity())
    }

    /// Ends control. The thread finishes the operation in progress, answers
    /// what still waits as stopped, runs `handback` and closes the pad. No
    /// later operation is accepted.
    ///
    /// The caller has already closed the admission of ordinary writes. The
    /// revocation here stops an operation that has begun to write; one that is
    /// still reading takes its generation afterwards, and only its admission
    /// refuses its first write.
    pub(crate) fn stop(&mut self, handback: Handback) -> Ended {
        self.shared.revoke();
        if let Some(lane) = self.lane.take() {
            // Before the queue closes, so the thread finds it there.
            let _ = lane.handback.send(handback);
        }
        Ended(self.ended.take())
    }
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
