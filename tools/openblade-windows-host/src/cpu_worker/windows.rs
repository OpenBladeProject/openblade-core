//! Windows transport for the CPU worker: the development protocol fixture
//! (`cpu-worker-fixture`) and the installed `OpenBlade.CpuTemperature`
//! helper (`service-live-readings-v1` for the Service,
//! `service-fan-stop-guardian-host-v1` for the Fan Stop guardian). Both
//! launch one job-owned child per generation over the same private pipes.
//! They differ only in the image, its command line and environment, and the
//! launcher's own admission.

use std::{
    future::Future,
    io,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, ready},
    time::Duration,
};

use tokio::{
    io::{AsyncRead, AsyncWrite, Join, ReadBuf},
    net::windows::named_pipe::NamedPipeServer,
    sync::{oneshot, watch},
    time::{Instant, sleep},
};

#[cfg(feature = "cpu-worker-fixture")]
use super::{Diagnostics, Readiness, STOP_TIMEOUT, Sample, Supervisor};
use super::{Exit, PrivateChild};

mod native;

#[cfg(feature = "cpu-worker-fixture")]
const FIXTURE_NAME: &str = "openblade-cpu-worker-fixture.exe";
/// The first timed exit check without a process signal, or after a failed
/// check; each further one doubles, up to `EXIT_RECHECK_LIMIT`.
const EXIT_RECHECK_FIRST: Duration = Duration::from_millis(10);
const EXIT_RECHECK_LIMIT: Duration = Duration::from_secs(1);
type Pipes = Join<NamedPipeServer, NamedPipeServer>;
type PipeDelivery = oneshot::Receiver<Result<Pipes, Fault>>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    /// The launcher's own admission, checked before any handle is created.
    Admission,
    Image,
    Pipe,
    Stderr,
    CreateJob,
    ConfigureJob,
    HandleList,
    JobList,
    CreateProcessWithJob,
    RegisterPipe,
    LaunchTask,
    ObserveExit,
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Fault {
    pub stage: Stage,
    pub win32: Option<i32>,
    kind: io::ErrorKind,
}

impl Fault {
    fn new(stage: Stage, error: io::Error) -> Self {
        Self {
            stage,
            win32: error.raw_os_error(),
            kind: error.kind(),
        }
    }

    fn as_io(self) -> io::Error {
        self.win32
            .map_or_else(|| self.kind.into(), io::Error::from_raw_os_error)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct NativeDiagnostics {
    pub transport: Option<Fault>,
    pub observation: Option<Fault>,
}

type FaultLog = Arc<Mutex<NativeDiagnostics>>;

/// A check the launcher runs on its blocking thread before it creates any
/// handle for a generation. A refusal launches nothing.
pub type Admission = Arc<dyn Fn() -> io::Result<()> + Send + Sync>;

/// Where an image is launched from.
#[derive(Clone)]
enum Directory {
    /// A fixed directory: the fixture's, or a test's.
    #[cfg(any(test, feature = "cpu-worker-fixture"))]
    Fixed(PathBuf),
    /// `%ProgramFiles%\OpenBlade`, resolved again for every launch, so a
    /// failure is a launch fault that is retried, not a lasting absence.
    #[cfg(any(
        feature = "service-live-readings-v1",
        feature = "service-fan-stop-guardian-host-v1"
    ))]
    Installed,
}

impl Directory {
    fn resolve(&self) -> io::Result<PathBuf> {
        match self {
            #[cfg(any(test, feature = "cpu-worker-fixture"))]
            Self::Fixed(directory) => Ok(directory.clone()),
            #[cfg(any(
                feature = "service-live-readings-v1",
                feature = "service-fan-stop-guardian-host-v1"
            ))]
            Self::Installed => installed_directory(),
        }
    }
}

/// `%ProgramFiles%\OpenBlade`.
#[cfg(all(
    not(test),
    any(
        feature = "service-live-readings-v1",
        feature = "service-fan-stop-guardian-host-v1"
    )
))]
fn installed_directory() -> io::Result<PathBuf> {
    Ok(crate::service_install_identity::program_files()?
        .join(crate::service_install_identity::INSTALL_DIRECTORY))
}

/// Tests never launch the installed helper, however they build its
/// launcher: its directory does not resolve for them.
#[cfg(all(
    test,
    any(
        feature = "service-live-readings-v1",
        feature = "service-fan-stop-guardian-host-v1"
    )
))]
fn installed_directory() -> io::Result<PathBuf> {
    Err(io::ErrorKind::Unsupported.into())
}

/// What one generation launches. The image name is fixed by its launcher
/// and there is no argument or environment override.
#[derive(Clone)]
struct Image {
    directory: Directory,
    name: &'static str,
    /// The command line after the image name, or empty.
    arguments: &'static str,
    /// The installed helper inherits this process's environment, as managed
    /// `Process.Start` gives it the Service's; the fixture gets none.
    inherit_environment: bool,
    /// The private pipe names' prefix.
    pipes: &'static str,
}

impl Image {
    /// The command line CreateProcessW is given beside the explicit
    /// application path: a fixed argv[0] and the fixed arguments.
    fn command_line(&self) -> String {
        if self.arguments.is_empty() {
            self.name.to_owned()
        } else {
            format!("{} {}", self.name, self.arguments)
        }
    }
}

/// Launches one generation per `attach` and records its native faults.
struct Launcher {
    image: Image,
    admission: Option<Admission>,
    faults: FaultLog,
}

impl Launcher {
    fn attach(&self) -> io::Result<PrivateChild<WorkerIo>> {
        let (stop, stop_rx) = watch::channel(None);
        let (exit_tx, exit) = watch::channel(Exit::Pending);
        let (pipe_tx, pipe_rx) = oneshot::channel();
        *self.faults.lock().unwrap() = NativeDiagnostics::default();
        let log = self.faults.clone();
        let image = self.image.clone();
        let admission = self.admission.clone();
        tokio::spawn(run_generation(
            async move {
                let launched = tokio::task::spawn_blocking(move || {
                    if let Some(admit) = admission {
                        admit().map_err(|error| Fault::new(Stage::Admission, error))?;
                    }
                    native::launch(&image)
                })
                .await;
                match launched {
                    Ok(Ok((owner, pipes))) => Launch::Started(owner, pipes.register()),
                    Ok(Err(fault)) => Launch::NoChild(fault),
                    Err(_) => Launch::Uncertain(Fault::new(
                        Stage::LaunchTask,
                        io::ErrorKind::Other.into(),
                    )),
                }
            },
            stop_rx,
            exit_tx,
            pipe_tx,
            log,
        ));
        Ok(PrivateChild {
            io: WorkerIo {
                pipes: None,
                delivery: pipe_rx,
                faults: self.faults.clone(),
            },
            stop,
            exit,
        })
    }

    fn diagnostics(&self) -> NativeDiagnostics {
        *self.faults.lock().unwrap()
    }
}

/// The installed `OpenBlade.CpuTemperature.exe --worker` helper, launched
/// from the installation directory as managed `WindowsCpuTemperatureChild`
/// launches it beside the Service.
#[cfg(any(
    feature = "service-live-readings-v1",
    feature = "service-fan-stop-guardian-host-v1"
))]
pub struct InstalledLauncher(Launcher);

#[cfg(any(
    feature = "service-live-readings-v1",
    feature = "service-fan-stop-guardian-host-v1"
))]
impl InstalledLauncher {
    /// Managed `WindowsCpuTemperatureChild.Start`'s image.
    pub const IMAGE: &'static str = "OpenBlade.CpuTemperature.exe";
    /// The helper refuses any other command line.
    pub const ARGUMENTS: &'static str = "--worker";

    /// The helper in `%ProgramFiles%\OpenBlade`, the directory the installed
    /// Service runs from, resolved for each launch. `admission` runs before
    /// every launch.
    pub fn new(admission: Admission) -> Self {
        Self(Launcher {
            image: Image {
                directory: Directory::Installed,
                name: Self::IMAGE,
                arguments: Self::ARGUMENTS,
                inherit_environment: true,
                pipes: "OpenBlade-CpuTemperature",
            },
            admission: Some(admission),
            faults: FaultLog::default(),
        })
    }

    /// One generation: the admission, then the job-owned launch, both on a
    /// blocking thread. The stream is released after creation and
    /// registration succeed.
    pub fn attach(&self) -> io::Result<PrivateChild<WorkerIo>> {
        self.0.attach()
    }

    /// The last generation's admission, launch, I/O and exit-observation
    /// faults.
    pub fn diagnostics(&self) -> NativeDiagnostics {
        self.0.diagnostics()
    }
}

/// Development-only entry point. The caller supplies its own fresh, trusted
/// fixture build directory. The image name is fixed and there is no argument
/// or environment override.
#[cfg(feature = "cpu-worker-fixture")]
pub struct FixtureSupervisor {
    launcher: Launcher,
    supervisor: Supervisor<WorkerIo>,
}

#[cfg(feature = "cpu-worker-fixture")]
impl FixtureSupervisor {
    pub fn new(directory: &std::path::Path) -> io::Result<Self> {
        if !directory.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            launcher: Launcher {
                image: Image {
                    directory: Directory::Fixed(directory.into()),
                    name: FIXTURE_NAME,
                    arguments: "",
                    inherit_environment: false,
                    pipes: "OpenBlade-CpuFixture",
                },
                admission: None,
                faults: FaultLog::default(),
            },
            supervisor: Supervisor::default(),
        })
    }

    pub async fn prepare(&mut self) -> bool {
        self.prepare_readiness().await.is_some()
    }

    pub async fn prepare_readiness(&mut self) -> Option<Readiness> {
        self.supervisor
            .prepare_readiness(|| self.launcher.attach())
            .await
    }

    pub async fn sample(&mut self) -> Option<Sample> {
        self.supervisor.sample(|| self.launcher.attach()).await
    }

    pub fn diagnostics(&self) -> (Diagnostics, NativeDiagnostics) {
        (self.supervisor.diagnostics(), self.launcher.diagnostics())
    }

    /// Request retirement and wait briefly for proof from the original process
    /// handle. A missed deadline leaves the lease fenced and the observer alive.
    pub async fn retire(&mut self) -> bool {
        let Some(lease) = &mut self.supervisor.lease else {
            return true;
        };
        lease.stop(Instant::now());
        tokio::time::timeout(
            STOP_TIMEOUT,
            lease.exit.wait_for(|state| *state == Exit::Confirmed),
        )
        .await
        .is_ok_and(|result| result.is_ok())
    }
}

trait ProcessOwner {
    fn close_job(&mut self);
    fn exited(&self) -> Result<bool, Fault>;
    /// A one-shot wakeup when the process handle signals, as managed
    /// `WaitForExitAsync` waits. It only prompts a check; `exited` is the
    /// proof. A dropped sender means no signal can arrive.
    fn exit_signal(&mut self) -> Result<oneshot::Receiver<()>, Fault>;
}

enum Launch<P, S> {
    Started(P, Result<S, Fault>),
    NoChild(Fault),
    Uncertain(Fault),
}

async fn run_generation<P: ProcessOwner, S>(
    launch: impl Future<Output = Launch<P, S>>,
    mut stop: watch::Receiver<Option<Instant>>,
    exit: watch::Sender<Exit>,
    delivery: oneshot::Sender<Result<S, Fault>>,
    faults: FaultLog,
) {
    let (mut owner, pipes) = match launch.await {
        Launch::Started(owner, pipes) => (owner, pipes),
        other => {
            let (fault, status) = match other {
                Launch::NoChild(fault) => (fault, Exit::Confirmed),
                Launch::Uncertain(fault) => (fault, Exit::Unobservable),
                Launch::Started(..) => unreachable!(),
            };
            faults.lock().unwrap().transport = Some(fault);
            exit.send_replace(status);
            let _ = delivery.send(Err(fault));
            return;
        }
    };
    let mut stopping = match pipes {
        Err(fault) => {
            faults.lock().unwrap().transport = Some(fault);
            let _ = delivery.send(Err(fault));
            true
        }
        Ok(io) => stop_requested(&stop) || delivery.send(Ok(io)).is_err(),
    };
    if stopping {
        owner.close_job();
    }

    // The process handle's own signal wakes the check, so nothing wakes
    // while the helper runs. Without that signal, or after a failed check,
    // checks back off to one a second instead.
    let mut signal = match owner.exit_signal() {
        Ok(signal) => Some(signal),
        Err(fault) => {
            faults.lock().unwrap().observation = Some(fault);
            None
        }
    };
    let mut recheck = EXIT_RECHECK_FIRST;
    loop {
        let observed = match owner.exited() {
            Ok(true) => {
                // Finish closing the generation before enabling replacement.
                owner.close_job();
                drop(owner);
                exit.send_replace(Exit::Confirmed);
                return;
            }
            Ok(false) => true,
            Err(fault) => {
                faults.lock().unwrap().observation = Some(fault);
                exit.send_replace(Exit::Unobservable);
                if !stopping {
                    owner.close_job();
                    stopping = true;
                }
                false
            }
        };
        let timed = (!observed || signal.is_none()).then(|| {
            let delay = recheck;
            recheck = (recheck * 2).min(EXIT_RECHECK_LIMIT);
            delay
        });
        // At least one branch is enabled: without a signal the check is timed.
        tokio::select! {
            _ = async { signal.as_mut().unwrap().await }, if signal.is_some() => {
                // Fired or abandoned, it cannot wake again.
                signal = None;
            }
            () = async { sleep(timed.unwrap()).await }, if timed.is_some() => {}
            _ = stop.changed(), if !stopping => {}
        }
        if !stopping && stop_requested(&stop) {
            owner.close_job();
            stopping = true;
        }
    }
}

fn stop_requested(stop: &watch::Receiver<Option<Instant>>) -> bool {
    stop.has_changed().is_err() || stop.borrow().is_some()
}

/// One generation's private pipe stream, delivered once its launch has
/// created and registered it.
pub struct WorkerIo {
    pipes: Option<Pipes>,
    delivery: PipeDelivery,
    faults: FaultLog,
}

impl WorkerIo {
    fn poll_pipes(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<&mut Pipes>> {
        if self.pipes.is_none() {
            self.pipes = Some(match ready!(Pin::new(&mut self.delivery).poll(cx)) {
                Ok(Ok(pipes)) => pipes,
                Ok(Err(fault)) => return Poll::Ready(Err(fault.as_io())),
                Err(_) => return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into())),
            });
        }
        Poll::Ready(Ok(self.pipes.as_mut().unwrap()))
    }

    fn record<T>(&self, stage: Stage, result: Poll<io::Result<T>>) -> Poll<io::Result<T>> {
        if let Poll::Ready(Err(error)) = &result {
            let mut faults = self.faults.lock().unwrap();
            faults.transport.get_or_insert_with(|| {
                Fault::new(
                    stage,
                    error
                        .raw_os_error()
                        .map_or_else(|| error.kind().into(), io::Error::from_raw_os_error),
                )
            });
        }
        result
    }
}

impl AsyncRead for WorkerIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let result = Pin::new(ready!(self.poll_pipes(cx))?).poll_read(cx, buf);
        self.record(Stage::Read, result)
    }
}

impl AsyncWrite for WorkerIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(ready!(self.poll_pipes(cx))?).poll_write(cx, buf);
        self.record(Stage::Write, result)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let result = Pin::new(ready!(self.poll_pipes(cx))?).poll_flush(cx);
        self.record(Stage::Write, result)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(ready!(self.poll_pipes(cx))?).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests;
