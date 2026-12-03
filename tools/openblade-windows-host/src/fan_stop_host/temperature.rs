//! The guardian's production [`TemperatureSource`]: managed
//! `SafeWindowsFanTemperatureSource` as `So6120ServiceDutyPlatform.
//! CreateTemperatureSource` builds it, over the readers the Service's live
//! readings use.
//!
//! - The CPU temperature is the installed `OpenBlade.CpuTemperature.exe
//!   --worker` helper's, launched in a kill-on-close job behind the read-only
//!   PawnIO admission and supervised by managed's reader
//!   (`cpu_worker::Supervisor` over `cpu_worker::windows::InstalledLauncher`
//!   and `pawnio::admission`). `prepare` is managed `PrepareAsync`: the
//!   helper's Ready exchange within 10 s, which never carries a temperature.
//!   A sample is one exchange within 1 s, aged from its own request
//!   (`Supervisor::sample_fresh`). Nothing is cached: a missing or refused
//!   PawnIO, a helper that cannot start, a cold start, a timeout, a malformed
//!   or terminal reply, an exit and the back-off all read as no temperature.
//! - The GPU temperature is NVML's behind the workload and D-state reads
//!   (`gpu_sampler`), through `ReadAsync`, or `ReadForFanStopAsync` in the
//!   Custom end mode: the same gate, session and lease the Service samples
//!   through, with the reader managed's guardian uses.
//!
//! Each reader runs on a thread this source owns, as each does in the
//! Service: the supervisor needs a runtime that keeps observing its helper
//! between samples, and the GPU sampler's handles never leave the thread
//! that built it, which also ends a held NVML session at the end of its
//! lease (`gpu_sampler::serve`). A read asks both at once and waits for both
//! on the sampler's reader thread, so it returns only when neither is still
//! reading. Managed reads them in turn; reading them side by side changes no
//! value and leaves the cycle's two-second bound more room. A source whose
//! readers could not start keeps the cause, and its preparation and every
//! read fail with it.
//!
//! Both readers watch the cycle's own cancellation flag. It stops the GPU
//! sample as managed's token does, after the step it is in. A CPU sample
//! that has started is left to its own 1 s bound, which keeps a healthy
//! helper where managed's token retires it, and one that has not started is
//! skipped; a cycle is cancelled only once it has timed out or the sampler
//! stops, so nothing uses that sample. A cancelled read returns no reading
//! at all.
//!
//! Dropping the source ends both threads once the read they are in has
//! returned. The GPU thread then ends a held NVML session. The CPU thread
//! drops its supervisor and its runtime, which closes the helper's job, so
//! Windows ends a helper that still runs; dropping the runtime first waits
//! on that thread for a launch still in flight, the admission and process
//! creation, whose helper it then ends the same way. Nothing else waits for
//! either thread: the owner's thread never reads a sensor and never waits
//! for one, so no reading, however slow, delays the return to Automatic.
//!
//! No sensor value is judged here. An incomplete, implausible or stale
//! reading is the domain thermal policy's to refuse (`thermal::Sample`),
//! and a cycle that outlives its bound is the sampler worker's (`safety`).

use super::safety::{PREPARATION, TemperatureSource};
use crate::cpu_worker::{PrivateChild, Supervisor};
use crate::gpu_sampler::{self, Cancellation, Factory, Reader};
use openblade_domain::fan_stop::sampler::Reading;
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
};

/// What a cancelled managed read raises.
const CANCELED: &str = "OperationCanceledException";
/// What a managed read raises once its source is disposed: here, a reader
/// thread that has ended.
const DISPOSED: &str = "ObjectDisposedException";
/// How long past the supervisor's own 10 s readiness bound a preparation
/// waits for its answer, so the wait is bounded here as well.
const PREPARATION_MARGIN: Duration = Duration::from_secs(1);

/// The installed CPU and GPU temperature readers of one activation.
pub struct Temperatures {
    /// The reader threads, or why they could not start.
    readers: Result<Readers, String>,
}

/// The requests of the two reader threads. Dropping them ends the threads.
struct Readers {
    cpu: UnboundedSender<CpuJob>,
    gpu: mpsc::Sender<GpuJob>,
}

impl Temperatures {
    /// The production source. It starts its two reader threads and reads
    /// nothing: `prepare` inspects PawnIO and launches the helper, and the
    /// first `read` makes the first Windows GPU read and, for a D0 GPU, the
    /// first NVML call. No test build has it: the PawnIO machine and the
    /// Windows GPU probes it composes do not exist there.
    #[cfg(not(test))]
    pub fn installed() -> Self {
        let launcher = crate::cpu_worker::windows::InstalledLauncher::new(Arc::new(
            crate::pawnio::admission(crate::pawnio::Windows),
        ));
        Self::over(move || launcher.attach(), gpu_sampler::windows_sampler())
    }

    /// The source over the helpers `attach` launches and the sampler `gpu`
    /// builds.
    fn over<S>(
        attach: impl FnMut() -> io::Result<PrivateChild<S>> + Send + 'static,
        gpu: Factory,
    ) -> Self
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        Self {
            readers: Readers::start(attach, gpu),
        }
    }

    fn readers(&self) -> Result<&Readers, String> {
        self.readers.as_ref().map_err(String::clone)
    }
}

/// Why a reader could not start, as every preparation and read then fails.
fn not_started(reader: &str, error: &io::Error) -> String {
    format!("IOException: the {reader} temperature reader did not start ({error})")
}

impl Readers {
    /// Starts both threads, or names the one that could not start. The CPU
    /// thread's runtime is built here, so a failure to build it is known
    /// before any read.
    fn start<S>(
        attach: impl FnMut() -> io::Result<PrivateChild<S>> + Send + 'static,
        gpu: Factory,
    ) -> Result<Self, String>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| not_started("CPU", &error))?;
        let (cpu, cpu_jobs) = unbounded_channel();
        thread::Builder::new()
            .name("fan-stop-cpu-temperature".into())
            .spawn(move || {
                runtime.block_on(serve_cpu(attach, cpu_jobs));
                // Dropping the runtime waits for a launch still on its
                // blocking pool, then drops the helper's generation with
                // its job handle: a helper that still runs ends with it.
            })
            .map_err(|error| not_started("CPU", &error))?;
        let (gpu_jobs, gpu_requests) = mpsc::channel();
        thread::Builder::new()
            .name("fan-stop-gpu-temperature".into())
            .spawn(move || {
                gpu_sampler::serve(gpu, &gpu_requests, |sampler, job: GpuJob| {
                    let reading = sampler.read(job.reader, &Token(&job.cancel));
                    let _ = job.reply.send(reading);
                });
            })
            .map_err(|error| not_started("GPU", &error))?;
        Ok(Self { cpu, gpu: gpu_jobs })
    }
}

impl TemperatureSource for Temperatures {
    fn prepare(&mut self) -> Result<bool, String> {
        let readers = self.readers()?;
        let (reply, prepared) = mpsc::channel();
        readers
            .cpu
            .send(CpuJob::Prepare(reply))
            .map_err(|_| DISPOSED)?;
        match prepared.recv_timeout(PREPARATION + PREPARATION_MARGIN) {
            Ok(ready) => Ok(ready),
            Err(RecvTimeoutError::Timeout) => Err("TimeoutException".into()),
            Err(RecvTimeoutError::Disconnected) => Err(DISPOSED.into()),
        }
    }

    fn read(&mut self, for_fan_stop: bool, cancel: &Arc<AtomicBool>) -> Result<Reading, String> {
        let readers = self.readers()?;
        if cancel.load(Ordering::Acquire) {
            return Err(CANCELED.into());
        }
        let (gpu_reply, gpu) = mpsc::channel();
        let gpu_asked = readers
            .gpu
            .send(GpuJob {
                reader: if for_fan_stop {
                    Reader::FAN_STOP
                } else {
                    Reader::ORDINARY
                },
                cancel: cancel.clone(),
                reply: gpu_reply,
            })
            .is_ok();
        let (cpu_reply, cpu) = mpsc::channel();
        let cpu_asked = readers
            .cpu
            .send(CpuJob::Sample {
                cancel: cancel.clone(),
                reply: cpu_reply,
            })
            .is_ok();
        // Both replies are awaited whatever the first one is, so the read
        // returns only when neither reader is still reading.
        let gpu = gpu_asked.then(|| gpu.recv().ok()).flatten();
        let cpu = cpu_asked.then(|| cpu.recv().ok()).flatten();
        if cancel.load(Ordering::Acquire) {
            return Err(CANCELED.into());
        }
        let (Some(gpu), Some(cpu)) = (gpu, cpu) else {
            return Err(DISPOSED.into());
        };
        Ok(Reading {
            cpu,
            gpu: gpu.celsius,
            gpu_inactive: gpu.inactive,
            gpu_powered_down: gpu.powered_down,
        })
    }
}

enum CpuJob {
    /// Managed `PrepareAsync`: whether the helper confirmed readiness.
    Prepare(mpsc::Sender<bool>),
    /// Managed `ReadAsync`: one fresh sample, or None.
    Sample {
        cancel: Arc<AtomicBool>,
        reply: mpsc::Sender<Option<i32>>,
    },
}

/// The CPU thread's loop: one job at a time over one supervisor, which the
/// runtime keeps serving between jobs. It ends when the source is dropped;
/// dropping the supervisor then retires a live helper.
async fn serve_cpu<S>(
    mut attach: impl FnMut() -> io::Result<PrivateChild<S>> + Send,
    mut jobs: UnboundedReceiver<CpuJob>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut supervisor = Supervisor::<S>::default();
    while let Some(job) = jobs.recv().await {
        match job {
            CpuJob::Prepare(reply) => {
                let _ = reply.send(supervisor.prepare(&mut attach).await);
            }
            CpuJob::Sample { cancel, reply } => {
                // A sample that has started keeps its own 1 s bound.
                let celsius = if cancel.load(Ordering::Acquire) {
                    None
                } else {
                    supervisor.sample_fresh(&mut attach).await.map(i32::from)
                };
                let _ = reply.send(celsius);
            }
        }
    }
}

struct GpuJob {
    reader: Reader,
    cancel: Arc<AtomicBool>,
    reply: mpsc::Sender<gpu_sampler::Reading>,
}

/// Managed's cancellation token alone: the guardian waits for every sample
/// it asks for.
struct Token<'a>(&'a AtomicBool);

impl Cancellation for Token<'_> {
    fn cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    fn unwanted(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests;
