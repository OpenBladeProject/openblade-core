use super::*;

use std::{
    collections::VecDeque,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tokio::{sync::oneshot::error::TryRecvError, task::yield_now, time::advance};

struct ScriptedProcess {
    closed: Arc<AtomicBool>,
    waits: Mutex<VecDeque<Result<bool, Fault>>>,
    /// Every exit check, so a test sees each wakeup.
    checks: Arc<AtomicUsize>,
    /// The process signal, or none when its registration fails.
    signal: Option<oneshot::Receiver<()>>,
}

impl ScriptedProcess {
    fn new(
        closed: Arc<AtomicBool>,
        waits: impl IntoIterator<Item = Result<bool, Fault>>,
        signal: Option<oneshot::Receiver<()>>,
    ) -> (Self, Arc<AtomicUsize>) {
        let checks = Arc::new(AtomicUsize::new(0));
        let process = Self {
            closed,
            waits: Mutex::new(waits.into_iter().collect()),
            checks: checks.clone(),
            signal,
        };
        (process, checks)
    }
}

const UNREGISTERED: Fault = Fault {
    stage: Stage::ObserveExit,
    win32: Some(8),
    kind: io::ErrorKind::OutOfMemory,
};

impl ProcessOwner for ScriptedProcess {
    fn close_job(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    fn exited(&self) -> Result<bool, Fault> {
        self.checks.fetch_add(1, Ordering::SeqCst);
        self.waits.lock().unwrap().pop_front().unwrap_or(Ok(false))
    }

    fn exit_signal(&mut self) -> Result<oneshot::Receiver<()>, Fault> {
        self.signal.take().ok_or(UNREGISTERED)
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
    let (fire, signal) = oneshot::channel();
    let (process, _) = ScriptedProcess::new(closed.clone(), [Ok(false), Ok(true)], Some(signal));
    assert!(
        complete_launch
            .send(Launch::Started(process, Ok(())))
            .is_ok()
    );
    yield_now().await;
    assert!(closed.load(Ordering::SeqCst));
    assert_eq!(*seen.borrow(), Exit::Pending);
    fire.send(()).unwrap();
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
    let (fire, signal) = oneshot::channel();
    let (process, checks) = ScriptedProcess::new(
        closed.clone(),
        [Err(wait), Ok(false), Ok(true)],
        Some(signal),
    );
    let task = tokio::spawn(run_generation(
        async move { Launch::Started(process, Err(registration)) },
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
    // A failed check is retried on a timer; a passing one then waits for
    // the process signal alone.
    advance(EXIT_RECHECK_FIRST).await;
    yield_now().await;
    assert_eq!(checks.load(Ordering::SeqCst), 2);
    assert_eq!(*seen.borrow(), Exit::Unobservable);
    advance(Duration::from_secs(3600)).await;
    yield_now().await;
    assert_eq!(checks.load(Ordering::SeqCst), 2);
    fire.send(()).unwrap();
    task.await.unwrap();
    assert_eq!(*seen.borrow(), Exit::Confirmed);
}

/// Managed `WaitForExitAsync`: a live helper wakes nothing until its process
/// signals or Stop is asked for, however long it runs.
#[tokio::test(start_paused = true)]
async fn a_live_helper_wakes_nothing_until_its_process_signals() {
    let (request_stop, stop) = watch::channel(None);
    let (exit, seen) = watch::channel(Exit::Pending);
    let (deliver, stream) = oneshot::channel::<Result<(), Fault>>();
    let closed = Arc::new(AtomicBool::new(false));
    let (fire, signal) = oneshot::channel();
    let (process, checks) = ScriptedProcess::new(
        closed.clone(),
        [Ok(false), Ok(false), Ok(true)],
        Some(signal),
    );
    let task = tokio::spawn(run_generation(
        async move { Launch::Started(process, Ok(())) },
        stop,
        exit,
        deliver,
        FaultLog::default(),
    ));
    assert_eq!(stream.await.unwrap(), Ok(()));
    for _ in 0..24 {
        advance(Duration::from_secs(3600)).await;
        yield_now().await;
    }
    assert_eq!(checks.load(Ordering::SeqCst), 1);
    assert!(!closed.load(Ordering::SeqCst));

    request_stop.send_replace(Some(Instant::now()));
    yield_now().await;
    assert!(closed.load(Ordering::SeqCst));
    assert_eq!(checks.load(Ordering::SeqCst), 2);
    advance(Duration::from_secs(3600)).await;
    yield_now().await;
    assert_eq!(checks.load(Ordering::SeqCst), 2);
    assert_eq!(*seen.borrow(), Exit::Pending);

    fire.send(()).unwrap();
    task.await.unwrap();
    assert_eq!(checks.load(Ordering::SeqCst), 3);
    assert_eq!(*seen.borrow(), Exit::Confirmed);
}

/// Exit checks that keep failing stay unobservable and back off to one a
/// second instead of spinning; so do checks with no process signal.
#[tokio::test(start_paused = true)]
async fn failing_or_unsignalled_exit_checks_back_off() {
    let wait = Fault::new(Stage::ObserveExit, io::Error::from_raw_os_error(6));
    for (waits, signalled) in [
        (vec![Err(wait); 1000], true),
        (vec![Ok(false); 1000], false),
    ] {
        let (_request_stop, stop) = watch::channel(None);
        let (exit, seen) = watch::channel(Exit::Pending);
        let (deliver, _stream) = oneshot::channel::<Result<(), Fault>>();
        let log = FaultLog::default();
        let (_fire, signal) = oneshot::channel();
        let (process, checks) = ScriptedProcess::new(
            Arc::new(AtomicBool::new(false)),
            waits,
            signalled.then_some(signal),
        );
        let task = tokio::spawn(run_generation(
            async move { Launch::Started(process, Ok(())) },
            stop,
            exit,
            deliver,
            log.clone(),
        ));
        for _ in 0..6000 {
            advance(EXIT_RECHECK_FIRST).await;
        }
        // At 0, then after 10, 20, ... 640 ms, then once a second: 66 checks
        // in 60 s, where a 10 ms poll would make 6000.
        let made = checks.load(Ordering::SeqCst);
        assert!((64..=67).contains(&made), "{signalled}: {made}");
        if signalled {
            assert_eq!(*seen.borrow(), Exit::Unobservable);
            assert_eq!(log.lock().unwrap().observation, Some(wait));
        } else {
            assert_eq!(*seen.borrow(), Exit::Pending);
            assert_eq!(log.lock().unwrap().observation, Some(UNREGISTERED));
        }
        task.abort();
    }
}

/// An abandoned process signal falls back to timed checks.
#[tokio::test(start_paused = true)]
async fn an_abandoned_process_signal_falls_back_to_timed_checks() {
    let (_request_stop, stop) = watch::channel(None);
    let (exit, seen) = watch::channel(Exit::Pending);
    let (deliver, _stream) = oneshot::channel::<Result<(), Fault>>();
    let (fire, signal) = oneshot::channel::<()>();
    drop(fire);
    let (process, checks) = ScriptedProcess::new(
        Arc::new(AtomicBool::new(false)),
        [Ok(false), Ok(false), Ok(true)],
        Some(signal),
    );
    let task = tokio::spawn(run_generation(
        async move { Launch::Started(process, Ok(())) },
        stop,
        exit,
        deliver,
        FaultLog::default(),
    ));
    for _ in 0..16 {
        yield_now().await;
    }
    assert_eq!(checks.load(Ordering::SeqCst), 2);
    advance(EXIT_RECHECK_FIRST).await;
    task.await.unwrap();
    assert_eq!(*seen.borrow(), Exit::Confirmed);
}

/// The native wait sends once when its handle signals, and a wait dropped
/// first unregisters without sending.
#[allow(unsafe_code)]
#[tokio::test]
async fn the_native_exit_wait_signals_once_its_handle_does() {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};
    let event = || {
        // SAFETY: an unnamed manual-reset event, owned at once.
        let handle = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        assert!(!handle.is_null());
        unsafe { OwnedHandle::from_raw_handle(handle) }
    };
    let set = event();
    let (wait, mut signal) = native::ExitWait::register(set.as_raw_handle()).unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(signal.try_recv(), Err(TryRecvError::Empty));
    // SAFETY: a live event handle.
    assert_ne!(unsafe { SetEvent(set.as_raw_handle()) }, 0);
    tokio::time::timeout(Duration::from_secs(5), signal)
        .await
        .expect("the wait never signalled")
        .unwrap();
    drop(wait);

    let unset = event();
    let (wait, signal) = native::ExitWait::register(unset.as_raw_handle()).unwrap();
    drop(wait);
    let dropped = tokio::time::timeout(Duration::from_secs(5), signal)
        .await
        .expect("dropping the wait never released its sender");
    assert!(dropped.is_err());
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
            directory: Directory::Fixed(PathBuf::from(r"C:\OpenBlade-admission-test-absent")),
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

/// The installed launcher keeps the admission it is given, so every launch
/// of the installed helper runs it first. Checked without launching: a lost
/// admission would otherwise start the real installed image.
#[cfg(any(
    feature = "service-live-readings-v1",
    feature = "service-fan-stop-guardian-host-v1"
))]
#[test]
fn the_installed_launcher_keeps_its_admission() {
    let launcher = InstalledLauncher::new(Arc::new(|| Err(io::Error::from_raw_os_error(1060))));
    assert!(matches!(launcher.0.image.directory, Directory::Installed));
    let admit = launcher
        .0
        .admission
        .as_ref()
        .expect("the admission was dropped");
    assert_eq!(admit().unwrap_err().raw_os_error(), Some(1060));
}

/// No test build resolves the installed helper's directory, so a launcher
/// a test builds for it, with or without an admission, launches nothing.
#[cfg(any(
    feature = "service-live-readings-v1",
    feature = "service-fan-stop-guardian-host-v1"
))]
#[test]
fn the_installed_directory_does_not_resolve_in_a_test_build() {
    assert_eq!(
        Directory::Installed.resolve().unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
}

/// The command line is the fixed image name and its fixed arguments.
#[test]
fn the_command_line_is_the_image_and_its_fixed_arguments() {
    let image = |arguments| Image {
        directory: Directory::Fixed(PathBuf::from(r"C:\Program Files\OpenBlade")),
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

/// The private pipes carry the protected DACL: no access for Everyone,
/// Anonymous or other users, as the default pipe DACL would give.
#[allow(unsafe_code)]
#[test]
fn the_private_pipes_admit_only_system_and_their_owner() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{
        Foundation::{GENERIC_WRITE, LocalFree},
        Security::{
            Authorization::{
                ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo,
                SDDL_REVISION_1, SE_KERNEL_OBJECT,
            },
            DACL_SECURITY_INFORMATION,
        },
        Storage::FileSystem::PIPE_ACCESS_INBOUND,
    };
    let (_server, client) = native::pipe(
        "OpenBlade-PipeSecurityTest",
        PIPE_ACCESS_INBOUND,
        GENERIC_WRITE,
    )
    .unwrap();
    let mut descriptor = std::ptr::null_mut();
    // SAFETY: a live handle with READ_CONTROL and writable outputs; the
    // descriptor is freed below.
    let result = unsafe {
        GetSecurityInfo(
            client.as_raw_handle(),
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    assert_eq!(result, 0);
    let mut text = std::ptr::null_mut();
    let mut length = 0;
    // SAFETY: the descriptor read above and writable outputs.
    let converted = unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &mut text,
            &mut length,
        )
    };
    assert_ne!(converted, 0);
    // SAFETY: the conversion returned `length` units, terminator included.
    let sddl = String::from_utf16(unsafe { std::slice::from_raw_parts(text, length as usize - 1) })
        .unwrap();
    // SAFETY: both were allocated with LocalAlloc by the calls above.
    unsafe {
        LocalFree(text.cast());
        LocalFree(descriptor);
    }
    assert!(sddl.starts_with("D:P"), "{sddl}");
    assert_eq!(sddl.matches("(A;").count(), 2, "{sddl}");
    assert!(sddl.contains(";;;SY)") && sddl.contains(";;;OW)"), "{sddl}");
}
