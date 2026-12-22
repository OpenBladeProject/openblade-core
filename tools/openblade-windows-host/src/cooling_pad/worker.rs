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
    sync::Arc,
    thread::{Builder, JoinHandle},
};
use tokio::sync::{
    mpsc::{self, error::TrySendError},
    oneshot,
};

/// Operations waiting for the thread. The maintenance loop has at most one,
/// and each of the Service's connections at most one.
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

struct Job {
    operation: Operation,
    cancel: Cancel,
    reply: oneshot::Sender<Result<Option<Reply>, Fault>>,
}

pub(crate) struct Worker {
    /// None once the worker was stopped.
    jobs: Option<mpsc::Sender<Job>>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

/// An operation in progress. Dropping it changes nothing: only Stop drops one,
/// and Stop revokes control, so the operation ends at its next admission. A
/// cancellation there instead would pause writes after a frame that completes,
/// and refuse the handback Stop owes.
pub(crate) struct Pending {
    /// Or why the operation was not queued.
    reply: Result<oneshot::Receiver<Result<Option<Reply>, Fault>>, Fault>,
}

impl Pending {
    pub(crate) async fn reply(self) -> Result<Option<Reply>, Fault> {
        self.reply?.await.unwrap_or_else(|_| Err(stopped()))
    }
}

fn stopped() -> Fault {
    Fault::Other("Cooling pad control has stopped.".to_owned())
}

fn busy() -> Fault {
    Fault::Other("Cooling pad control is busy. Try again.".to_owned())
}

impl Worker {
    /// Starts the thread, which builds the runtime itself: nothing it owns
    /// crosses threads.
    pub(crate) fn start<P: Provider + 'static>(
        shared: Arc<Shared>,
        build: impl FnOnce(Arc<Shared>) -> Runtime<P> + Send + 'static,
    ) -> io::Result<Self> {
        let (jobs, mut queue) = mpsc::channel::<Job>(QUEUE);
        let owned = shared.clone();
        let thread = Builder::new()
            .name("openblade-cooling-pad".to_owned())
            .spawn(move || {
                let mut runtime = build(owned);
                while let Some(job) = queue.blocking_recv() {
                    let operation =
                        AssertUnwindSafe(|| run(&mut runtime, job.operation, &job.cancel));
                    // The runtime stays valid: a panic leaves its state as an
                    // uncertain write does.
                    let ended = catch_unwind(operation)
                        .unwrap_or_else(|_| Err(runtime.recover_from_panic()));
                    // The caller may have gone.
                    let _ = job.reply.send(ended);
                }
                runtime.drain();
            })?;
        Ok(Self {
            jobs: Some(jobs),
            shared,
            thread: Some(thread),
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
        let job = Job {
            operation,
            cancel,
            reply,
        };
        let queued = match &self.jobs {
            Some(jobs) => jobs.try_send(job).map_err(|refused| match refused {
                TrySendError::Full(_) => busy(),
                TrySendError::Closed(_) => stopped(),
            }),
            None => Err(stopped()),
        };
        Pending {
            reply: queued.map(|()| ended),
        }
    }

    /// Ends control and closes the pad without a write once the operation in
    /// progress has ended. No later operation is accepted.
    pub(crate) fn stop(&mut self) {
        self.shared.revoke();
        self.jobs = None;
    }

    /// Whether the thread has ended, which has closed the pad's handle.
    pub(crate) fn ended(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
