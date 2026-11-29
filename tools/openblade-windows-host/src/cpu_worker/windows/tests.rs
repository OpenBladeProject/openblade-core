use super::*;

use std::{
    collections::VecDeque,
    sync::atomic::{AtomicBool, Ordering},
};
use tokio::{sync::oneshot::error::TryRecvError, task::yield_now, time::advance};

struct ScriptedProcess {
    closed: Arc<AtomicBool>,
    waits: Mutex<VecDeque<Result<bool, Fault>>>,
}

impl ProcessOwner for ScriptedProcess {
    fn close_job(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    fn exited(&self) -> Result<bool, Fault> {
        self.waits.lock().unwrap().pop_front().unwrap_or(Ok(false))
    }
}

#[tokio::test(start_paused = true)]
async fn pre_creation_failures_keep_native_stage_and_code() {
    for (stage, code) in [
        (Stage::ConfigureJob, 6),
        (Stage::JobList, 87),
        (Stage::CreateProcessWithJob, 5),
    ] {
        let (_stop_tx, stop) = watch::channel(None);
        let (exit, seen) = watch::channel(Exit::Pending);
        let (deliver, stream) = oneshot::channel::<Result<(), Fault>>();
        let log = FaultLog::default();
        let fault = Fault::new(stage, io::Error::from_raw_os_error(code));
        run_generation(
            async move { Launch::<ScriptedProcess, ()>::NoChild(fault) },
            stop,
            exit,
            deliver,
            log.clone(),
        )
        .await;
        assert_eq!(stream.await.unwrap(), Err(fault));
        assert_eq!(*seen.borrow(), Exit::Confirmed);
        assert_eq!(log.lock().unwrap().transport, Some(fault));
    }
}

#[tokio::test(start_paused = true)]
async fn stop_during_launch_never_delivers_the_late_stream() {
    let (request_stop, stop) = watch::channel(None);
    let (exit, seen) = watch::channel(Exit::Pending);
    let (deliver, mut stream) = oneshot::channel();
    let (complete_launch, pending_launch) = oneshot::channel();
    let closed = Arc::new(AtomicBool::new(false));
    let task = tokio::spawn(run_generation(
        async move { pending_launch.await.unwrap() },
        stop,
        exit,
        deliver,
        FaultLog::default(),
    ));
    yield_now().await;
    assert_eq!(stream.try_recv(), Err(TryRecvError::Empty));
    request_stop.send_replace(Some(Instant::now()));
    assert_eq!(*seen.borrow(), Exit::Pending);
    assert!(
        complete_launch
            .send(Launch::Started(
                ScriptedProcess {
                    closed: closed.clone(),
                    waits: Mutex::new(VecDeque::from([Ok(false), Ok(true)])),
                },
                Ok(())
            ))
            .is_ok()
    );
    yield_now().await;
    assert!(closed.load(Ordering::SeqCst));
    assert_eq!(*seen.borrow(), Exit::Pending);
    advance(EXIT_POLL_INTERVAL).await;
    task.await.unwrap();
    assert_eq!(*seen.borrow(), Exit::Confirmed);
    assert_eq!(stream.try_recv(), Err(TryRecvError::Closed));
}

#[tokio::test(start_paused = true)]
async fn pipe_registration_failure_waits_for_exact_exit_after_a_failed_wait() {
    let (_stop_tx, stop) = watch::channel(None);
    let (exit, seen) = watch::channel(Exit::Pending);
    let (deliver, stream) = oneshot::channel::<Result<(), Fault>>();
    let log = FaultLog::default();
    let closed = Arc::new(AtomicBool::new(false));
    let registration = Fault::new(Stage::RegisterPipe, io::Error::from_raw_os_error(87));
    let wait = Fault::new(Stage::ObserveExit, io::Error::from_raw_os_error(6));
    let observed_close = closed.clone();
    let task = tokio::spawn(run_generation(
        async move {
            Launch::Started(
                ScriptedProcess {
                    closed: observed_close,
                    waits: Mutex::new(VecDeque::from([Err(wait), Ok(false), Ok(true)])),
                },
                Err(registration),
            )
        },
        stop,
        exit,
        deliver,
        log.clone(),
    ));
    assert_eq!(stream.await.unwrap(), Err(registration));
    assert!(closed.load(Ordering::SeqCst));
    assert_eq!(*seen.borrow(), Exit::Unobservable);
    assert_eq!(
        *log.lock().unwrap(),
        NativeDiagnostics {
            transport: Some(registration),
            observation: Some(wait),
        }
    );
    advance(EXIT_POLL_INTERVAL).await;
    yield_now().await;
    assert_eq!(*seen.borrow(), Exit::Unobservable);
    advance(EXIT_POLL_INTERVAL).await;
    task.await.unwrap();
    assert_eq!(*seen.borrow(), Exit::Confirmed);
}

#[tokio::test(start_paused = true)]
async fn lost_launch_result_does_not_certify_no_child() {
    let (_stop_tx, stop) = watch::channel(None);
    let (exit, seen) = watch::channel(Exit::Pending);
    let (deliver, stream) = oneshot::channel::<Result<(), Fault>>();
    let log = FaultLog::default();
    let fault = Fault::new(Stage::LaunchTask, io::ErrorKind::Other.into());
    run_generation(
        async move { Launch::<ScriptedProcess, ()>::Uncertain(fault) },
        stop,
        exit,
        deliver,
        log.clone(),
    )
    .await;
    assert_eq!(stream.await.unwrap(), Err(fault));
    assert_eq!(*seen.borrow(), Exit::Unobservable);
    assert_eq!(log.lock().unwrap().transport, Some(fault));
}

/// A refused admission launches nothing: the generation reports no child,
/// with the refusal's stage and code, and its exit is certain.
#[tokio::test]
async fn a_refused_admission_launches_nothing() {
    let admitted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls = admitted.clone();
    let launcher = Launcher {
        image: Image {
            // Never reached: the admission refuses first.
            directory: PathBuf::from(r"C:\OpenBlade-admission-test-absent"),
            name: "OpenBlade.CpuTemperature.exe",
            arguments: "--worker",
            inherit_environment: true,
            pipes: "OpenBlade-AdmissionTest",
        },
        admission: Some(Arc::new(move || {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(io::Error::from_raw_os_error(1060))
        })),
        faults: FaultLog::default(),
    };
    let mut child = launcher.attach().unwrap();
    let exit = *child
        .exit
        .wait_for(|exit| *exit != Exit::Pending)
        .await
        .unwrap();
    assert_eq!(exit, Exit::Confirmed);
    assert_eq!(admitted.load(Ordering::SeqCst), 1);
    let fault = launcher.diagnostics().transport.unwrap();
    assert_eq!((fault.stage, fault.win32), (Stage::Admission, Some(1060)));
    let mut byte = [0; 1];
    assert!(
        tokio::io::AsyncReadExt::read(&mut child.io, &mut byte)
            .await
            .is_err()
    );
}

/// The command line is the fixed image name and its fixed arguments.
#[test]
fn the_command_line_is_the_image_and_its_fixed_arguments() {
    let image = |arguments| Image {
        directory: PathBuf::from(r"C:\Program Files\OpenBlade"),
        name: "OpenBlade.CpuTemperature.exe",
        arguments,
        inherit_environment: true,
        pipes: "OpenBlade-CpuTemperature",
    };
    assert_eq!(
        image("--worker").command_line(),
        "OpenBlade.CpuTemperature.exe --worker"
    );
    assert_eq!(image("").command_line(), "OpenBlade.CpuTemperature.exe");
}

/// Only a verbatim drive prefix is removed from the launched path.
#[test]
fn a_verbatim_drive_prefix_is_removed() {
    for (path, plain) in [
        (
            r"\\?\C:\Program Files\OpenBlade\x.exe",
            r"C:\Program Files\OpenBlade\x.exe",
        ),
        (
            r"C:\Program Files\OpenBlade\x.exe",
            r"C:\Program Files\OpenBlade\x.exe",
        ),
        (r"\\?\UNC\server\share\x.exe", r"\\?\UNC\server\share\x.exe"),
        (r"\\?\Volume{0}\x.exe", r"\\?\Volume{0}\x.exe"),
        (r"\\?\C:", r"\\?\C:"),
    ] {
        let path = std::path::Path::new(path);
        assert_eq!(native::plain(path), std::path::Path::new(plain), "{path:?}");
    }
}
