//! Applies what the read source's adapter rounds find
//! (`mailbox_read::power_observation`, `service-power-observation-v1`), as
//! managed `RefreshPowerSourceClassificationAsync` does every 15 s:
//!
//! - A class other than the one whose saved intent was last applied under
//!   this Windows power generation ([`Applied`]) is a changed power source,
//!   whether this round or a request's own step read it first: it is a
//!   lifecycle cause like a Windows power-kind change, once, so the same
//!   tick's reconciliation applies the destination through its own fresh
//!   admission (`lifecycle::reconcile_lifecycle`).
//! - Any other class writes nothing. After a round that classified nothing it
//!   only makes a parked cause due again, as managed reruns its deferred
//!   transition at the next observation.
//! - An unclassified or conflicting round writes nothing and keeps the class
//!   held, published as retained, and pauses thermal convergence
//!   (`Storage::observed_power`).
//!
//! It is skipped in low power, while a request holds the operation gate or
//! the read lane, while the Fan Stop guardian owns the hardware and while the
//! device is unverified, as managed's is. It is also skipped, where managed's
//! is not, while the console user's write capture is refused: no console
//! user, a locked session or a competing controller. Its class is stored for
//! that user's writes, which are refused too. A dark display does not skip
//! it. Its read job asks for no live reading, so it never touches the GPU.
use super::*;
use crate::installed::readiness::{
    mailbox_read::{ReadSource, power_observation::Verdict},
    subscription::Publication,
};
use crate::service_status::observation::PowerClass;
use tokio::{sync::watch, time::timeout_at};

/// What the last round means for the lifecycle tick that follows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super::super) struct PowerNews {
    /// The class is another than the one last applied.
    pub(super) changed: bool,
    /// The class was confirmed after a round or step that classified nothing.
    pub(super) recovered: bool,
}

/// Managed's consumed `Automation.PowerSource` under Windows AC: the class
/// whose saved intent was last applied at every class, `None` for any class,
/// and the Windows power generation it holds for.
pub(in super::super::super) type Applied = (Option<i32>, u64);

impl Runtime {
    /// One step of the adapter classification: at most one read job, and the
    /// verdict of the round it ends.
    pub(in crate::installed::readiness) async fn observe_power_class(
        &self,
        reader: &ReadSource,
        publisher: &watch::Sender<Arc<Publication>>,
    ) -> io::Result<()> {
        if self.gate() == Gate::Low {
            return Ok(());
        }
        let Some(generation) = reader.power_class_due(Instant::now()) else {
            return Ok(());
        };
        // Managed takes its operation gate without waiting and leaves the
        // classification to the next pass when a request holds it.
        let Ok(_serial) = self.gate.try_lock() else {
            return Ok(());
        };
        let observer = reader.power_observer();
        let captured = match self.lifecycle_pair() {
            Some(pair) => self.capture(&pair.sid, pair.session, reader.custody()),
            None => Err(io::ErrorKind::PermissionDenied.into()),
        };
        let storage = match captured {
            Ok((storage, _)) => storage,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            // No user's store takes the class now.
            Err(_) => {
                observer.skip(generation, Instant::now());
                return Ok(());
            }
        };
        // The sample may take most of the gap a sleep is told by.
        self.running();
        // The job is a whole read of its own, so its failure is a new reason.
        let stood = reader.in_doubt();
        let (deadline, read) = reader.power_class_read(publisher, generation);
        if let Ok(Err(error)) = timeout_at(deadline, read).await
            && is_fatal_admission(&error)
        {
            return Err(error);
        }
        let Some((generation, verdict)) = observer.finish(Instant::now()) else {
            return Ok(());
        };
        let held = storage.power_class(generation)?;
        let mut doubted = false;
        match verdict {
            Verdict::Classified(class) => {
                storage.observe_power(class, generation)?;
                let changed = match self.power_applied.get() {
                    Some((applied, at)) if at == generation => {
                        applied.is_some_and(|applied| applied != class)
                    }
                    _ => true,
                };
                // Consumed here, so a cause that cannot run is not raised at
                // every round.
                self.power_applied.set(Some((Some(class), generation)));
                let news = self.power_news.get();
                self.power_news.set(PowerNews {
                    changed: news.changed || changed,
                    recovered: news.recovered || held.1 != PowerClass::Confirmed,
                });
            }
            Verdict::Unclassified => {
                doubted = reader.found_no_class(stood);
                storage.retain_power(generation, PowerClass::Retained)?;
            }
            Verdict::Conflicting => storage.retain_power(generation, PowerClass::Conflicting)?,
        }
        // The read job has published what an unchanged class projects.
        if doubted || storage.power_class(generation)? != held {
            reader.republish(publisher)?;
        }
        Ok(())
    }

    /// Records what a reconciliation at every class applied: the class its
    /// steps read, or any when it found nothing to change. One that ended
    /// without a class leaves the next class a change.
    pub(in super::super) fn applied_power(
        &self,
        classes: Classes,
        debt: Debt,
        unchanged: bool,
        storage: &Storage,
    ) -> io::Result<()> {
        let generation = self.power_generation.get().and_then(|read| read());
        let Some(generation) =
            generation.filter(|_| classes == Classes::ALL && debt == Debt::Settled)
        else {
            return Ok(());
        };
        match storage.power_class(generation)?.0 {
            None if !unchanged => {}
            class => self.power_applied.set(Some((class, generation))),
        }
        Ok(())
    }

    /// `applied_power` after a reconciliation at every class or at USB-C
    /// alone, settled or still owed.
    #[cfg(test)]
    pub(in crate::installed::readiness) fn applied_power_for_tests(
        &self,
        every: bool,
        settled: bool,
        unchanged: bool,
        storage: &Storage,
    ) {
        let classes = if every {
            Classes::ALL
        } else {
            Classes::of([2])
        };
        let debt = if settled {
            Debt::Settled
        } else {
            Debt::owed(classes)
        };
        self.applied_power(classes, debt, unchanged, storage)
            .unwrap();
    }

    /// The verdict of a class round that names `class` a change at the current
    /// Windows power.
    #[cfg(all(
        test,
        feature = "service-lighting-restore-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(in crate::installed::readiness) fn class_news_for_tests(&self, class: i32) {
        let at = self.power_generation.get().and_then(|read| read()).unwrap();
        self.power_applied.set(Some((Some(class), at)));
        self.power_news.set(PowerNews {
            changed: true,
            recovered: false,
        });
    }

    /// Another controller dropped the owed cause: the class there is now is
    /// not applied over what the user chose in it, as managed's blocked
    /// transition consumes the class it classified.
    pub(in super::super) fn drop_power(&self) {
        if let Some(generation) = self.power_generation.get().and_then(|read| read()) {
            self.power_applied.set(Some((None, generation)));
        }
    }

    /// `base` with the power source this pair's status reports: under fresh
    /// Windows AC the class held for the current generation, else the coarse
    /// external source the metadata observed.
    pub(in super::super::super) fn classified(
        &self,
        base: Snapshot,
        fresh: &dyn Fresh,
        storage: &Storage,
    ) -> io::Result<Snapshot> {
        let (held, state) = match fresh.power_generation() {
            Some(generation) if fresh.on_battery() == Some(false) => {
                storage.power_class(generation)?
            }
            _ => Default::default(),
        };
        Ok(base.with_power_class(held, state))
    }
}
