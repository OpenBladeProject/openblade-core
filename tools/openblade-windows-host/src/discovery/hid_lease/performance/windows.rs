//! Private Win32 composition. Construct and retire the lease on the observation thread.
//! The firmware lease and the matrix lease use the shared control HID
//! transport (`openblade_platform_windows::control_hid`); this module keeps
//! the Service's own process fences, transaction pool and admission.

use super::{
    Admission, Authorize, Frame, Limit, ObservationProof, Port, ReadAdmission, Reader, Selection,
    Transactions, Transfer, blocked, reviewed_descriptor, reviewed_selection, verify_admission,
};
use crate::discovery::{
    hid_lease::{LeaseIdentity, windows::MetadataHandle},
    windows::WindowsMetadata,
};
use openblade_platform_windows::control_hid::{FeatureOperation, FeatureReport, HidAccess};
use std::{io, sync::atomic::AtomicBool};

/// A frame the performance reader or the lighting encoder built from a
/// reviewed typed request (`Transfer`, `MatrixReport`).
struct Encoded<const N: usize>([u8; N]);

impl<const N: usize> FeatureReport<N> for Encoded<N> {
    fn feature_report(&self) -> [u8; N] {
        self.0
    }
}

type Operation<const N: usize> = FeatureOperation<N>;

mod functional;

static OCCUPIED: AtomicBool = AtomicBool::new(false);
// Matrix feature I/O in this process, one report at a time: held from a
// report's issue until its terminal completion, by a render job's matrix
// lease and by the animated stream's (`stream`).
#[cfg(feature = "service-lighting-v1")]
static MATRIX_IO: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "service-lighting-v1")]
mod stream;
#[cfg(feature = "service-lighting-v1")]
pub(crate) use stream::native_matrix_stream;
// Canceling Windows I/O or reopening the handle does not flush the firmware
// reply mailbox, so one pool spans every lease in this process and frees an
// ID only with proof that its reply is gone (see `transactions`).
static TRANSACTIONS: Transactions = Transactions::randomized();

#[cfg(feature = "service-thermal-mutation-v1")]
pub(super) fn quarantine(ids: &[u8]) {
    TRANSACTIONS.quarantine(ids);
}

/// Whether `quarantine` withholds a free ID of the pool the native workers
/// share: it quarantines one the pool just reserved and released.
#[cfg(all(test, feature = "service-thermal-mutation-v1"))]
pub(super) fn quarantines_process_pool(quarantine: &dyn Fn(&[u8])) -> bool {
    // Callers share the one pool, so they count its free IDs one at a time.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(pair) = TRANSACTIONS.reserve_pair() else {
        return false;
    };
    pair.into_iter().for_each(|id| TRANSACTIONS.release(id));
    let free = TRANSACTIONS.free();
    quarantine(&pair[..1]);
    TRANSACTIONS.free() + 1 == free
}

#[cfg(all(test, feature = "service-thermal-mutation-v1"))]
#[test]
fn the_native_quarantine_reaches_the_process_pool() {
    assert!(quarantines_process_pool(
        &super::mutation::quarantine_native
    ));
}

pub(super) struct NativePort {
    lease: Option<Lease>,
    identity: Option<LeaseIdentity>,
    /// The exact matrix collection (`Port::open_matrix`), retired with the
    /// control lease.
    #[cfg(feature = "service-lighting-v1")]
    matrix: Option<MatrixLease>,
}

struct Lease {
    operation: Option<Operation<{ super::FRAME_LENGTH }>>,
    handle: MetadataHandle,
}

#[cfg(feature = "service-lighting-v1")]
struct MatrixLease {
    operation: Option<Operation<{ openblade_protocol::lighting::matrix::FEATURE_REPORT_LENGTH }>>,
    handle: MetadataHandle,
    identity: super::super::RoleIdentity,
}

use super::worker::{Job, Reading, Worker};

// The collection found on a laptop without a reviewed usage pair. It outlives
// a worker: the read source builds a new one after every stop.
static KEPT: super::functional::Kept = super::functional::Kept::new();

pub(crate) fn native_worker(
    authorize: impl Fn() -> Option<Admission> + Send + Sync + 'static,
) -> Worker {
    Worker::new(move |job| run(&authorize, job, None), Some(&OCCUPIED))
}

/// The installed Service's reader. On a laptop without a reviewed usage pair
/// its job finds the control collection and reads it instead, when the caller
/// asked for that (`Queries::reviewed`).
pub(crate) fn native_read_worker(
    authorize: impl Fn() -> Option<ReadAdmission> + Send + Sync + 'static,
) -> Worker<ReadAdmission> {
    Worker::new(
        move |job| run(&authorize, job, Some(&KEPT)),
        Some(&OCCUPIED),
    )
}

fn run<A: ObservationProof>(
    authorize: &impl Fn() -> Option<A>,
    job: Job,
    kept: Option<&super::functional::Kept>,
) -> io::Result<Option<Reading<A>>> {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
    else {
        return Ok(None);
    };
    let limit = job.limit();
    let mut authorize = || authorize().filter(|admission| admission.matches_session(job.session));
    let Some(admission) = authorize().filter(|admission| admission.readable()) else {
        return Ok(None);
    };
    let Ok((port, selection)) = NativePort::open(&mut authorize, admission, limit) else {
        // Nothing was opened. A laptop whose usage pair is reviewed is refused
        // again here, before a HID scan.
        if let (Some(kept), Some(query)) = (kept, &job.queries.reviewed) {
            let read = super::functional::read(
                &WindowsMetadata,
                kept,
                query.on_battery,
                &mut authorize,
                admission,
                &job,
            );
            if let Ok(observation) = runtime.block_on(read)? {
                query.publish(observation);
            }
        }
        return Ok(None);
    };
    let mut reader = Reader::new(port, admission);
    runtime.block_on(async {
        let bound = reader
            .port
            .bind(selection, &mut authorize, admission, limit)
            .is_ok();
        reader.job(&mut authorize, &job, bound).await
    })
}

impl NativePort {
    fn open<A: ObservationProof>(
        authorize: Authorize<'_, A>,
        admission: A,
        limit: Limit<'_>,
    ) -> io::Result<(Self, Selection)> {
        limit.check()?;
        let selection = Selection::fresh(&WindowsMetadata, limit.cancelled)?;
        if !reviewed_selection(&selection) {
            return Err(blocked("unsupported firmware performance model or role"));
        }
        verify_admission(authorize, admission)?;
        limit.check()?;
        // Managed's control opener (`WindowsRazerHidSessionOpener` accepts
        // `ReadyWithAccessFallback`): read/write, or zero access when that
        // open is denied. `bind` verifies the opened identity either way.
        let handle = MetadataHandle::open(&selection.hint.path, HidAccess::ReadWriteOrMetadata)?;
        let port = Self {
            lease: Some(Lease {
                operation: None,
                handle,
            }),
            identity: None,
            #[cfg(feature = "service-lighting-v1")]
            matrix: None,
        };
        Ok((port, selection))
    }

    fn bind<A: ObservationProof>(
        &mut self,
        selection: Selection,
        authorize: Authorize<'_, A>,
        admission: A,
        limit: Limit<'_>,
    ) -> io::Result<()> {
        limit.check()?;
        let identity = LeaseIdentity::verify(
            selection,
            &WindowsMetadata,
            &self.lease.as_ref().expect("opened firmware lease").handle,
            limit.cancelled,
        )?;
        if !reviewed_descriptor(identity.descriptor) {
            return Err(blocked("unsupported opened firmware HID role"));
        }
        verify_admission(authorize, admission)?;
        limit.check()?;
        self.identity = Some(identity);
        Ok(())
    }
}

impl Port for NativePort {
    fn transactions(&self) -> &Transactions {
        &TRANSACTIONS
    }
    fn verify(&mut self, limit: Limit<'_>) -> io::Result<()> {
        let lease = self
            .lease
            .as_ref()
            .ok_or_else(|| blocked("firmware HID lease retired"))?;
        let identity = self
            .identity
            .as_ref()
            .ok_or_else(|| blocked("firmware HID identity unavailable"))?;
        identity.revalidate(&WindowsMetadata, &lease.handle, limit.cancelled)
    }

    fn submit(&mut self, transfer: Transfer, limit: Limit<'_>) -> io::Result<()> {
        let lease = self
            .lease
            .as_mut()
            .ok_or_else(|| blocked("firmware HID lease retired"))?;
        if lease.operation.is_some() {
            return Err(blocked("firmware HID operation still outstanding"));
        }
        limit.check()?;
        let mut operation = match transfer {
            Transfer::SendGetter(frame) => Operation::set(&Encoded(frame)),
            #[cfg(feature = "service-thermal-mutation-v1")]
            Transfer::SendMutation(frame) => Operation::set(&Encoded(frame)),
            Transfer::ReceiveReply => Operation::get(),
        }?;
        operation.issue(&lease.handle)?;
        lease.operation = Some(operation);
        Ok(())
    }

    fn poll(&mut self) -> Option<io::Result<(usize, Frame)>> {
        let lease = self.lease.as_mut()?;
        Operation::complete(&lease.handle, &mut lease.operation)
    }

    fn cancel(&mut self) {
        if let Some(lease) = self.lease.as_mut() {
            Operation::cancel(&lease.handle, &mut lease.operation);
        }
        #[cfg(feature = "service-lighting-v1")]
        if let Some(matrix) = self.matrix.as_mut() {
            Operation::cancel(&matrix.handle, &mut matrix.operation);
        }
    }

    fn poll_retirement(&mut self) -> io::Result<bool> {
        let _ = self.poll();
        // The matrix lease retires first; the control lease, the port's
        // proof of retirement, only once it has.
        #[cfg(feature = "service-lighting-v1")]
        {
            let _ = self.poll_matrix();
            if let Some(matrix) = &mut self.matrix {
                if matrix.operation.is_some() {
                    return Ok(false);
                }
                matrix.handle.retire()?;
                drop(self.matrix.take());
            }
        }
        let Some(lease) = &mut self.lease else {
            return Ok(true);
        };
        if lease.operation.is_some() {
            return Ok(false);
        }

        // ConfigMgr drains callbacks synchronously. A stalled unregister
        // keeps this thread and the process-wide fence occupied.
        lease.handle.retire()?;
        drop(self.lease.take());
        Ok(true)
    }

    /// Managed `ProductionLightingFactory`'s matrix opener: exactly one
    /// exact consumer collection, opened for writing, whose opened metadata
    /// and fresh candidates match its selection. Only while the control
    /// lease is live, so both retire together.
    #[cfg(feature = "service-lighting-v1")]
    fn open_matrix(&mut self, limit: Limit<'_>) -> io::Result<()> {
        if self.lease.is_none() || self.identity.is_none() {
            return Err(blocked("firmware HID lease retired"));
        }
        if self.matrix.is_some() {
            return Ok(());
        }
        // A report the stream's lane left outstanding keeps `MATRIX_IO`
        // until the lane sees it complete, up to one slow poll later. Every
        // job opens its collection before anything is sent, so a job refuses
        // here, before its setters, instead of failing after them. Untested:
        // `NativePort` needs a live control lease, and the fixture's port has
        // no `MATRIX_IO`.
        if MATRIX_IO.load(std::sync::atomic::Ordering::Acquire) {
            return Err(blocked("a keyboard matrix report is still outstanding"));
        }
        limit.check()?;
        let identity = super::select_matrix(&WindowsMetadata, limit.cancelled)?;
        limit.check()?;
        // Read/write only: managed's matrix opener refuses a collection it
        // can open only with zero access.
        let handle = MetadataHandle::open(identity.path(), HidAccess::ReadWrite)?;
        identity.verify(&WindowsMetadata, &handle, limit.cancelled)?;
        self.matrix = Some(MatrixLease {
            operation: None,
            handle,
            identity,
        });
        Ok(())
    }

    #[cfg(feature = "service-lighting-v1")]
    fn submit_matrix(
        &mut self,
        report: &super::MatrixReport,
        limit: Limit<'_>,
    ) -> Result<(), super::Unwritten> {
        use super::Unwritten;
        let matrix = self.matrix.as_mut().ok_or(Unwritten::Unsent)?;
        if matrix.operation.is_some() {
            return Err(Unwritten::Unsent);
        }
        matrix
            .identity
            .verify(&WindowsMetadata, &matrix.handle, limit.cancelled)
            .map_err(|_| Unwritten::Unsent)?;
        limit.check().map_err(|_| Unwritten::Unsent)?;
        let mut operation = Operation::set(&Encoded(*report)).map_err(|_| Unwritten::Unsent)?;
        if MATRIX_IO
            .compare_exchange(
                false,
                true,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
            )
            .is_err()
        {
            return Err(Unwritten::Unsent);
        }
        // Managed poisons its writer on any native matrix failure: a call
        // the driver refused may still have reached the keyboard.
        if operation.issue(&matrix.handle).is_err() {
            MATRIX_IO.store(false, std::sync::atomic::Ordering::Release);
            return Err(Unwritten::InDoubt);
        }
        matrix.operation = Some(operation);
        Ok(())
    }

    #[cfg(feature = "service-lighting-v1")]
    fn poll_matrix(&mut self) -> Option<io::Result<()>> {
        let matrix = self.matrix.as_mut()?;
        let completion = Operation::complete(&matrix.handle, &mut matrix.operation)?;
        MATRIX_IO.store(false, std::sync::atomic::Ordering::Release);
        Some(completion.map(|_| ()))
    }
}

impl Drop for NativePort {
    fn drop(&mut self) {
        // Only explicit retirement proves that Windows returned all resources.
        // On unregister error or unwind retain the handle and any operation.
        std::mem::forget(self.lease.take());
        #[cfg(feature = "service-lighting-v1")]
        std::mem::forget(self.matrix.take());
    }
}

#[cfg(test)]
#[test]
fn native_firmware_observation_links() {
    // Retain the Windows composition in the test image without invoking it.
    let link = |authorize: fn() -> Option<Admission>| native_worker(authorize);
    std::hint::black_box(link as fn(fn() -> Option<Admission>) -> Worker);
}

#[cfg(feature = "service-thermal-mutation-v1")]
pub(super) fn mutation_worker(
    permit: std::sync::Arc<dyn super::mutation::Permit>,
) -> Worker<ReadAdmission> {
    Worker::new(
        move |job| {
            // Nothing is sent before the port opens, so a refusal or failure
            // up to then is a job that was not applied: `Ok(None)`, as the read
            // worker reports it (`run`). An error here would mark the lane's
            // stop unconfirmed and fence every later mutation and owned-Stop
            // cleanup behind a write that never started.
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
            else {
                return Ok(None);
            };
            let limit = job.limit();
            let mut authorize = || permit.authorize();
            let Some(admission) = authorize() else {
                return Ok(None);
            };
            let Ok((port, selection)) = NativePort::open(&mut authorize, admission, limit) else {
                return Ok(None);
            };
            let mut reader = Reader::new(port, admission);
            let observed = runtime.block_on(async {
                let result = if reader
                    .port
                    .bind(selection, &mut authorize, admission, limit)
                    .is_ok()
                {
                    reader.mutation_job(&*permit, &job.queries, limit).await
                } else {
                    None
                };
                reader.retire(None).await?;
                Ok::<_, io::Error>(result)
            })?;
            Ok(observed
                .filter(|_| limit.check().is_ok() && permit.result_admitted(admission))
                .map(|performance| Reading::thermal(admission, performance)))
        },
        Some(&OCCUPIED),
    )
}

/// The write worker sends nothing before its port opens, so an open that
/// fails is a job that was not applied, as for the read worker: an error
/// would leave the mutation lane's stop unconfirmed and fence every later
/// mutation and owned-Stop cleanup (`ReadSource::drain_mutation`). The
/// service tests drive the same outcome through the fixture
/// (`State::mutation_open_fails`); this pins the production worker to it.
#[cfg(all(test, feature = "service-thermal-mutation-v1"))]
#[test]
fn a_mutation_port_that_fails_to_open_is_not_applied() {
    let source = include_str!("windows.rs");
    let start = source.find("pub(super) fn mutation_worker(").unwrap();
    let worker = &source[start..start + source[start..].find("Some(&OCCUPIED)").unwrap()];
    assert!(worker.contains(
        "let Ok((port, selection)) = NativePort::open(&mut authorize, admission, limit) else {\n                return Ok(None);"
    ));
    assert!(worker.contains(".build()\n            else {\n                return Ok(None);"));
    assert!(!worker.contains("limit)?;") && !worker.contains(".build()?"));
    // The job the fixture runs too, which reports its unanswered requests.
    assert!(worker.contains("reader.mutation_job(&*permit, &job.queries, limit).await"));
}

/// The firmware lease opens the control collection as managed's control
/// opener does, with the access fallback the transport tests pin; the
/// matrix leases keep managed's read/write-only matrix open. `NativePort`
/// needs a live collection, so this pins the source.
#[cfg(test)]
#[test]
fn only_the_control_lease_falls_back_to_zero_access() {
    let source = include_str!("windows.rs");
    let control = &source[source.find("    fn open<A: ObservationProof>(").unwrap()..];
    let control = &control[..control.find("\n    }\n").unwrap()];
    assert_eq!(control.matches("HidAccess::").count(), 1);
    assert!(
        control.contains(
            "MetadataHandle::open(&selection.hint.path, HidAccess::ReadWriteOrMetadata)?"
        )
    );
    let fallbacks = |source: &str| source.matches("HidAccess::ReadWriteOrMetadata").count();
    // This test names it twice more.
    assert_eq!(fallbacks(source), 3);
    assert_eq!(fallbacks(include_str!("windows/stream.rs")), 0);
    // Functional discovery opens its candidates as the control collection.
    assert_eq!(fallbacks(include_str!("windows/functional.rs")), 1);
    assert_eq!(
        include_str!("windows/stream.rs")
            .matches("HidAccess::ReadWrite)")
            .count(),
        1
    );
}

/// Only the installed Service's reader looks for a collection, and only once
/// the reviewed one could not be opened. Neither the observer nor a writer
/// does. `run` needs a live collection, so this pins the source.
#[cfg(test)]
#[test]
fn only_the_installed_reader_looks_for_a_collection() {
    let source = include_str!("windows.rs");
    let code = &source[..source.find("fn native_firmware_observation_links").unwrap()];
    assert_eq!(code.matches("KEPT").count(), 2);
    let worker = |name: &str| {
        let body = &code[code.find(&format!("pub(crate) fn {name}(")).unwrap()..];
        &body[..body.find("\n}\n").unwrap()]
    };
    assert!(worker("native_read_worker").contains("run(&authorize, job, Some(&KEPT))"));
    assert!(worker("native_worker").contains("run(&authorize, job, None)"));
    let run = &code[code.find("\nfn run<A: ObservationProof>(").unwrap()..];
    let refused = run
        .find("let Ok((port, selection)) = NativePort::open(")
        .unwrap();
    let read = run.find("functional::read(").unwrap();
    let opened = run.find("Reader::new(port, admission)").unwrap();
    assert!(refused < read && read < opened);
    assert_eq!(code.matches("functional::read(").count(), 1);
    // An unconfirmed retirement must fail the job, which keeps `OCCUPIED`.
    assert!(run.contains("if let Ok(observation) = runtime.block_on(read)? {"));
}
