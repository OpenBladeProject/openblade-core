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
//! value and leaves the cycle's two-second bound more room.
//!
//! The cycle's cancellation reaches the GPU sample as managed's token does:
//! it stops after the step it is in. A CPU sample that has started is left
//! to its own 1 s bound, which keeps a healthy helper, and one that has not
//! started is skipped. A cancelled read returns no reading at all.
//!
//! Dropping the source ends both threads once the read they are in has
//! returned. The GPU thread then ends a held NVML session. The CPU thread
//! drops its supervisor and its runtime, which closes the helper's job, so
//! Windows ends a helper that still runs. Nothing here waits for either: the
//! owner's thread never reads a sensor and never waits for one, so no
//! reading, however slow, delays the return to Automatic.
//!
//! No sensor value is judged here. An incomplete, implausible or stale
//! reading is the domain thermal policy's to refuse (`thermal::Sample`),
//! and a cycle that outlives its bound is the sampler worker's (`safety`).

use super::safety::TemperatureSource;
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
/// thread that could not start or has ended.
const DISPOSED: &str = "ObjectDisposedException";
/// How often a waiting read looks at its cycle's cancellation.
const CANCEL_POLL: Duration = Duration::from_millis(20);

/// The installed CPU and GPU temperature readers of one activation.
pub struct Temperatures {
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
    /// builds. A thread that cannot start drops its requests, so every read
    /// then fails as a disposed source's does.
    fn over<S>(
        attach: impl FnMut() -> io::Result<PrivateChild<S>> + Send + 'static,
        gpu: Factory,
    ) -> Self
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (cpu, cpu_jobs) = unbounded_channel();
        let _ = thread::Builder::new()
            .name("fan-stop-cpu-temperature".into())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                runtime.block_on(serve_cpu(attach, cpu_jobs));
                // Dropping the runtime drops the helper's generation with
                // its job handle: a helper that still runs ends with it.
            });
        let (gpu_jobs, gpu_requests) = mpsc::channel();
        let _ = thread::Builder::new()
            .name("fan-stop-gpu-temperature".into())
            .spawn(move || {
                gpu_sampler::serve(gpu, &gpu_requests, |sampler, job: GpuJob| {
                    let reading = sampler.read(job.reader, &Token(&job.cancel));
                    let _ = job.reply.send(reading);
                });
            });
        Self { cpu, gpu: gpu_jobs }
    }
}

impl TemperatureSource for Temperatures {
    fn prepare(&mut self) -> Result<bool, String> {
        let (reply, prepared) = mpsc::channel();
        self.cpu
            .send(CpuJob::Prepare(reply))
            .map_err(|_| DISPOSED)?;
        prepared.recv().map_err(|_| DISPOSED.into())
    }

    fn read(&mut self, for_fan_stop: bool, cancel: &AtomicBool) -> Result<Reading, String> {
        if cancel.load(Ordering::Acquire) {
            return Err(CANCELED.into());
        }
        // The token both readers watch, raised here once `cancel` is set.
        let token = Arc::new(AtomicBool::new(false));
        let (gpu_reply, gpu) = mpsc::channel();
        let gpu = self
            .gpu
            .send(GpuJob {
                reader: if for_fan_stop {
                    Reader::FAN_STOP
                } else {
                    Reader::ORDINARY
                },
                cancel: token.clone(),
                reply: gpu_reply,
            })
            .ok()
            .map(|()| gpu);
        let (cpu_reply, cpu) = mpsc::channel();
        let cpu = self
            .cpu
            .send(CpuJob::Sample {
                cancel: token.clone(),
                reply: cpu_reply,
            })
            .ok()
            .map(|()| cpu);
        // Both replies are awaited whatever the first one is, so the read
        // returns only when neither reader is still reading.
        let gpu = gpu.and_then(|reply| await_reply(&reply, cancel, &token));
        let cpu = cpu.and_then(|reply| await_reply(&reply, cancel, &token));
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

/// Waits for a reader's reply, raising `token` once `cancel` is set. None
/// when the reader ended without replying.
fn await_reply<T>(reply: &mpsc::Receiver<T>, cancel: &AtomicBool, token: &AtomicBool) -> Option<T> {
    loop {
        match reply.recv_timeout(CANCEL_POLL) {
            Ok(value) => return Some(value),
            Err(RecvTimeoutError::Disconnected) => return None,
            Err(RecvTimeoutError::Timeout) => {
                if cancel.load(Ordering::Acquire) {
                    token.store(true, Ordering::Release);
                }
            }
        }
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
