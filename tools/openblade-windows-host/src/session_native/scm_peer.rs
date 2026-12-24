//! Standard-user readonly SCM/TCB-bound Service generation. Never firmware Authority.
#![allow(unsafe_code)]
use super::service_client::{
    InstalledObservationAuthority, InstalledServiceAuthority, InstalledServiceGeneration,
    ServiceAuthorityError,
};
use crate::{
    loaded_origin::Origin,
    native_package::{self, InstalledPackage},
    scm_identity::Registration,
};
use std::{
    cell::{Cell, RefCell},
    ffi::OsString,
    io,
    num::NonZeroU32,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    sync::Arc,
};
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_PARAMETER, FILETIME, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        Services::{
            SERVICE_AUTO_START, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STOP_PENDING,
            SERVICE_STOPPED, SERVICE_WIN32_OWN_PROCESS,
        },
        Threading::{
            GetProcessId, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
        },
    },
};

pub(super) struct WindowsInstalledServiceAuthority {
    origin: Arc<Origin>,
}
impl WindowsInstalledServiceAuthority {
    pub(super) fn from_agent(origin: Arc<Origin>) -> io::Result<Self> {
        super::verify_origin(&origin)?;
        if origin.session == 0 || !origin.committed().map_err(super::origin_error)? {
            return Err(deny());
        }
        Ok(Self { origin })
    }
}
struct Generation {
    origin: Arc<Origin>,
    package: RefCell<InstalledPackage>,
    registration: Registration,
    process: OwnedHandle,
    pid: NonZeroU32,
    created: u64,
    image: std::path::PathBuf,
    command: OsString,
    state: Cell<u8>,
}
impl InstalledServiceAuthority for WindowsInstalledServiceAuthority {
    fn acquire_generation(
        &self,
    ) -> Result<Box<dyn InstalledServiceGeneration + '_>, ServiceAuthorityError> {
        self.acquire()
            .map(|g| Box::new(g) as Box<dyn InstalledServiceGeneration>)
    }
}
// Every generation runs the Service of this Agent's own package. That Service
// answers ObserveState only with a status whose mailbox read finished for this
// call; without the reader, without a read, or while another owner holds the
// device it refuses (`serve_observation`). It never answers from an old status.
impl InstalledObservationAuthority for WindowsInstalledServiceAuthority {}
impl WindowsInstalledServiceAuthority {
    fn acquire(&self) -> Result<Generation, ServiceAuthorityError> {
        super::verify_origin(&self.origin)?;
        // A stopped or changing Service is unavailable whatever the package
        // says, and reading the package re-hashes it, so classify it first.
        // Only a running Service goes on to the full validation below.
        let mut package = before_package(
            Registration::open("OpenBlade")
                .and_then(|registration| {
                    registration.query(std::ffi::OsStr::new(""), SERVICE_AUTO_START)
                })
                .map(|scm| scm.state),
            native_package::read_installed_package,
        )?;
        if package.agent_path != self.origin.image {
            return Err(ServiceAuthorityError::Denied(deny()));
        }
        let mut command = OsString::from("\"");
        command.push(&package.service_path);
        command.push("\"");
        let registration = Registration::open("OpenBlade")?;
        let first = registration.query(&command, SERVICE_AUTO_START)?;
        let pid = classify_service(first, None)?;
        let (process, (actual, created, image)) =
            open_service(pid, || registration.query(&command, SERVICE_AUTO_START))?;
        if actual != pid.get() || image != package.service_path || created == 0 {
            return Err(ServiceAuthorityError::Denied(deny()));
        }
        package.require_current()?;
        if classify_service(registration.query(&command, SERVICE_AUTO_START)?, Some(pid))? != pid {
            return Err(ServiceAuthorityError::Denied(deny()));
        }
        super::verify_origin(&self.origin)?;
        let generation = Generation {
            origin: self.origin.clone(),
            package: RefCell::new(package),
            registration,
            process,
            pid,
            created,
            image,
            command,
            state: Cell::new(0),
        };
        generation.verify_live_process()?;
        Ok(generation)
    }
}
/// The Service's process under the PID the SCM just named, with what identifies
/// it. This is the one and only PID open. Inheritance is false and no token
/// rights or process QUERY_INFORMATION are requested by this readonly supplier.
fn open_service(
    pid: NonZeroU32,
    registration: impl FnOnce() -> io::Result<crate::scm_identity::ScmEvidence>,
) -> Result<(OwnedHandle, Identity), ServiceAuthorityError> {
    // SAFETY: a plain open by PID; a non-null result is an owned handle.
    let process = unsafe {
        let raw = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid.get(),
        );
        if raw.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(OwnedHandle::from_raw_handle(raw))
        }
    };
    let process = opened(process, registration)?;
    let identity = identity(&process)?;
    // It still runs, so it ran all along.
    wait(&process)?;
    Ok((process, identity))
}
/// `metadata`, whose failure is a denial only while the process runs. Windows
/// has no image path for an exited one (error 31), and an exit proves nothing
/// against the Service: the process is retired.
fn identity(process: &OwnedHandle) -> Result<Identity, ServiceAuthorityError> {
    metadata(process).or_else(|error| {
        wait(process)?;
        Err(error.into())
    })
}
/// A process's PID, creation time and image path.
type Identity = (u32, u64, std::path::PathBuf);
/// The Service's process can end after the SCM named it and before this open.
/// Windows then answers that no process has this PID (error 87: with these
/// fixed rights and a nonzero PID it has no other meaning), so the Service is
/// unavailable, as it is once the SCM says it stopped. The registration must
/// still be the exact one. Every other failed open stays a denial.
fn opened<T>(
    process: io::Result<T>,
    registration: impl FnOnce() -> io::Result<crate::scm_identity::ScmEvidence>,
) -> Result<T, ServiceAuthorityError> {
    match process {
        Err(error) if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) => {
            classify_service(registration()?, None)?;
            Err(ServiceAuthorityError::Unavailable)
        }
        process => Ok(process?),
    }
}
/// The Service state decides whether the package is worth reading. A Service
/// that is starting, stopping or stopped grants no authority either way, and its
/// configuration is validated in full once it runs. An unreadable state falls
/// through to the full path, which reports the same failure.
fn before_package<T>(
    state: io::Result<u32>,
    read: impl FnOnce() -> io::Result<T>,
) -> Result<T, ServiceAuthorityError> {
    if matches!(
        state,
        Ok(SERVICE_START_PENDING | SERVICE_STOP_PENDING | SERVICE_STOPPED)
    ) {
        return Err(ServiceAuthorityError::Unavailable);
    }
    Ok(read()?)
}
impl InstalledServiceGeneration for Generation {
    fn verify_live_process(&self) -> Result<NonZeroU32, ServiceAuthorityError> {
        verify_retained(
            &self.state,
            || wait(&self.process),
            || {
                super::verify_origin(&self.origin)?;
                observe_retained(
                    &self.process,
                    (self.pid, self.created, &self.image),
                    || self.package.borrow_mut().require_current(),
                    || self.registration.query(&self.command, SERVICE_AUTO_START),
                )
            },
        )
    }

    // The cheap half of `verify_retained`: the sticky state, a zero-timeout
    // wait on the original process handle, and the Agent's origin lifetime, an
    // atomic; no package read and no SCM query.
    // An exit, a sticky outcome or a lost origin is only a doubt here; the
    // full proof classifies it.
    #[cfg(openblade_agent_lighting)]
    fn unchanged(&self) -> bool {
        unchanged_retained(&self.state, self.origin.lifetime(), || wait(&self.process))
    }
}
/// Everything `verify_live_process` checks while the retained process runs. It
/// can end at any point in here. That retires it, unless something is wrong
/// besides: another registration, or a process that is not the original one.
fn observe_retained(
    process: &OwnedHandle,
    (pid, created, image): (NonZeroU32, u64, &std::path::Path),
    mut require_current: impl FnMut() -> io::Result<()>,
    query: impl FnOnce() -> io::Result<crate::scm_identity::ScmEvidence>,
) -> Result<NonZeroU32, ServiceAuthorityError> {
    require_current()?;
    let availability = classify_service(query()?, Some(pid));
    if matches!(&availability, Err(ServiceAuthorityError::Denied(_))) {
        return availability;
    }
    let actual = identity(process)?;
    if (actual.0, actual.1, actual.2.as_path()) != (pid.get(), created, image) {
        return Err(ServiceAuthorityError::Denied(deny()));
    }
    require_current()?;
    availability
}
// Origin/package/query/identity errors stay denied, except of a process that has
// ended. Operational availability is classified only after the exact immutable
// configuration has been validated.
pub(super) fn classify_service(
    s: crate::scm_identity::ScmEvidence,
    original: Option<NonZeroU32>,
) -> Result<NonZeroU32, ServiceAuthorityError> {
    if !s.matches_config
        || s.service_type != SERVICE_WIN32_OWN_PROCESS
        || original.is_some_and(|pid| s.process_id != 0 && s.process_id != pid.get())
    {
        return Err(ServiceAuthorityError::Denied(deny()));
    }
    match s.state {
        SERVICE_RUNNING => {
            NonZeroU32::new(s.process_id).ok_or_else(|| ServiceAuthorityError::Denied(deny()))
        }
        SERVICE_START_PENDING | SERVICE_STOP_PENDING | SERVICE_STOPPED => {
            Err(ServiceAuthorityError::Unavailable)
        }
        _ => Err(ServiceAuthorityError::Denied(deny())),
    }
}
fn verify_retained<T>(
    state: &Cell<u8>,
    wait_original: impl Fn() -> Result<(), ServiceAuthorityError>,
    observe: impl FnOnce() -> Result<T, ServiceAuthorityError>,
) -> Result<T, ServiceAuthorityError> {
    match state.get() {
        1 => return Err(ServiceAuthorityError::Retired),
        2 => return Err(ServiceAuthorityError::Denied(deny())),
        _ => (),
    }
    let result = (|| {
        wait_original()?;
        let observation = observe();
        // A temporary StopPending still waits on THIS object. Never reopen here.
        // A real mismatch remains sticky even if exit is observed simultaneously.
        if matches!(&observation, Err(ServiceAuthorityError::Denied(_))) {
            return observation;
        }
        wait_original()?;
        observation
    })();
    match &result {
        Err(ServiceAuthorityError::Retired) => state.set(1),
        Err(ServiceAuthorityError::Denied(_)) => state.set(2),
        _ => (),
    }
    result
}

/// `verify_retained` without its observation, as a yes or a doubt: no sticky
/// outcome, a live origin lifetime and an original process that has not
/// exited. The wait is not made once the state or the lifetime doubts.
#[cfg(openblade_agent_lighting)]
fn unchanged_retained(
    state: &Cell<u8>,
    lifetime: &crate::origin_lifetime::Lifetime,
    wait_original: impl Fn() -> Result<(), ServiceAuthorityError>,
) -> bool {
    state.get() == 0 && lifetime.verify().is_ok() && wait_original().is_ok()
}

fn wait(process: &OwnedHandle) -> Result<(), ServiceAuthorityError> {
    match unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } {
        WAIT_TIMEOUT => Ok(()),
        WAIT_OBJECT_0 => Err(ServiceAuthorityError::Retired),
        _ => Err(ServiceAuthorityError::Denied(deny())),
    }
}
fn metadata(process: &OwnedHandle) -> io::Result<Identity> {
    let mut created = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let mut text = vec![0u16; 32768];
    let mut n = text.len() as u32;
    let pid = unsafe { GetProcessId(process.as_raw_handle()) };
    if pid == 0
        || unsafe {
            GetProcessTimes(
                process.as_raw_handle(),
                &mut created,
                &mut exit,
                &mut kernel,
                &mut user,
            )
        } == 0
        || unsafe {
            QueryFullProcessImageNameW(process.as_raw_handle(), 0, text.as_mut_ptr(), &mut n)
        } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if n == 0 || n as usize >= text.len() {
        return Err(deny());
    }
    Ok((
        pid,
        (created.dwHighDateTime as u64) << 32 | created.dwLowDateTime as u64,
        OsString::from_wide(&text[..n as usize]).into(),
    ))
}
fn deny() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "readonly Service generation evidence lost or unavailable",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_stopped_or_changing_service_is_unavailable_without_reading_the_package() {
        for state in [SERVICE_START_PENDING, SERVICE_STOP_PENDING, SERVICE_STOPPED] {
            let reads = Cell::new(0);
            let result = before_package(Ok(state), || {
                reads.set(reads.get() + 1);
                Ok(())
            });
            assert!(matches!(result, Err(ServiceAuthorityError::Unavailable)));
            assert_eq!(reads.get(), 0);
        }
    }

    #[test]
    fn a_running_or_unreadable_service_still_reads_and_validates_the_package() {
        for state in [
            Ok(SERVICE_RUNNING),
            Err(io::ErrorKind::PermissionDenied.into()),
        ] {
            let reads = Cell::new(0);
            let result = before_package(state, || {
                reads.set(reads.get() + 1);
                Ok(7)
            });
            assert!(matches!(result, Ok(7)));
            assert_eq!(reads.get(), 1);
        }
        // A package that cannot be read stays a denial, not an unavailable Service.
        let denied = before_package(Ok(SERVICE_RUNNING), || -> io::Result<()> {
            Err(io::ErrorKind::InvalidData.into())
        });
        assert!(matches!(denied, Err(ServiceAuthorityError::Denied(_))));
    }

    #[test]
    fn a_process_that_ended_before_its_open_is_unavailable() {
        // Windows gives no process a PID this high.
        let gone = NonZeroU32::new(u32::MAX - 3).unwrap();
        // Whether the SCM has noticed yet makes no difference.
        for (state, pid) in [
            (SERVICE_RUNNING, gone.get()),
            (SERVICE_START_PENDING, 0),
            (SERVICE_STOP_PENDING, gone.get()),
            (SERVICE_STOPPED, 0),
        ] {
            assert!(matches!(
                open_service(gone, || Ok(scm(state, pid, true))),
                Err(ServiceAuthorityError::Unavailable)
            ));
        }
        assert!(matches!(
            open_service(gone, || Ok(scm(SERVICE_STOPPED, 0, false))),
            Err(ServiceAuthorityError::Denied(_))
        ));
    }

    #[test]
    fn a_running_process_is_opened_and_identified() {
        let own = NonZeroU32::new(std::process::id()).unwrap();
        let Ok((process, (pid, created, image))) = open_service(own, || panic!("it runs")) else {
            panic!("own process");
        };
        assert_eq!(pid, own.get());
        assert_ne!(created, 0);
        assert_eq!(image, std::env::current_exe().unwrap());
        assert!(wait(&process).is_ok());
    }

    /// A process that runs until the test ends it.
    struct Running(std::process::Child);
    impl Running {
        fn new() -> Self {
            // It waits for its input, which stays open.
            Self(
                std::process::Command::new("cmd.exe")
                    .args(["/d", "/q", "/k"])
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::null())
                    .spawn()
                    .unwrap(),
            )
        }
        fn pid(&self) -> NonZeroU32 {
            NonZeroU32::new(self.0.id()).unwrap()
        }
        fn end(&mut self) {
            self.0.kill().unwrap();
            self.0.wait().unwrap();
        }
    }
    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Windows still opens an ended process while someone holds it.
    #[test]
    fn a_process_that_ended_once_opened_is_retired() {
        let mut service = Running::new();
        service.end();
        assert!(matches!(
            open_service(service.pid(), || panic!("it opened")),
            Err(ServiceAuthorityError::Retired)
        ));
    }

    #[test]
    fn a_service_that_ends_during_the_retained_check_is_retired() {
        for state in [SERVICE_RUNNING, SERVICE_STOP_PENDING, SERVICE_STOPPED] {
            let mut service = Running::new();
            let pid = service.pid();
            let Ok((process, (_, created, image))) = open_service(pid, || panic!("it runs")) else {
                panic!("own child");
            };
            let sticky = Cell::new(0);
            let mut check = |ends: bool, evidence| {
                verify_retained(
                    &sticky,
                    || wait(&process),
                    || {
                        observe_retained(
                            &process,
                            (pid, created, &image),
                            || Ok(()),
                            || {
                                if ends {
                                    service.end();
                                }
                                Ok(evidence)
                            },
                        )
                    },
                )
            };
            assert!(matches!(
                check(false, scm(SERVICE_RUNNING, pid.get(), true)),
                Ok(checked) if checked == pid
            ));
            assert!(matches!(
                check(true, scm(state, pid.get(), true)),
                Err(ServiceAuthorityError::Retired)
            ));
            assert_eq!(sticky.get(), 1);
        }
    }

    #[test]
    fn an_exit_excuses_neither_another_registration_nor_another_process() {
        let mut service = Running::new();
        let pid = service.pid();
        let Ok((process, (_, created, image))) = open_service(pid, || panic!("it runs")) else {
            panic!("own child");
        };
        let observe = |created, evidence| {
            observe_retained(&process, (pid, created, &image), || Ok(()), || Ok(evidence))
        };
        assert!(matches!(
            observe(created + 1, scm(SERVICE_RUNNING, pid.get(), true)),
            Err(ServiceAuthorityError::Denied(_))
        ));
        service.end();
        for evidence in [
            scm(SERVICE_STOPPED, 0, false),
            scm(SERVICE_RUNNING, pid.get() + 4, true),
        ] {
            let sticky = Cell::new(0);
            let waited = Cell::new(false);
            // It ended after the first wait.
            let running_at_first = || {
                if waited.replace(true) {
                    wait(&process)
                } else {
                    Ok(())
                }
            };
            assert!(matches!(
                verify_retained(&sticky, running_at_first, || observe(created, evidence)),
                Err(ServiceAuthorityError::Denied(_))
            ));
            assert_eq!(sticky.get(), 2);
        }
    }

    #[test]
    fn a_running_process_that_cannot_be_identified_is_denied() {
        // A handle that may only wait answers no question about its process.
        // SAFETY: a plain open of this process; a non-null result is owned.
        let process = unsafe {
            let raw = OpenProcess(PROCESS_SYNCHRONIZE, 0, std::process::id());
            assert!(!raw.is_null());
            OwnedHandle::from_raw_handle(raw)
        };
        assert!(matches!(
            identity(&process),
            Err(ServiceAuthorityError::Denied(error)) if error.raw_os_error() == Some(5)
        ));
    }

    #[test]
    fn a_failed_open_is_otherwise_still_a_denial() {
        // Any other error, whatever the SCM says.
        for code in [5, 6, 8, 1168] {
            let failed: io::Result<()> = Err(io::Error::from_raw_os_error(code));
            assert!(matches!(
                opened(failed, || panic!("the SCM does not excuse this")),
                Err(ServiceAuthorityError::Denied(error)) if error.raw_os_error() == Some(code)
            ));
        }
        // An ended process of a registration that is no longer the exact one.
        for registration in [
            Ok(scm(SERVICE_RUNNING, 17, false)),
            Ok(scm(SERVICE_STOPPED, 0, false)),
            Ok(scm(99, 17, true)),
            Err(io::Error::from_raw_os_error(5)),
        ] {
            assert!(matches!(
                opened(ended(), || registration),
                Err(ServiceAuthorityError::Denied(_))
            ));
        }
        assert!(matches!(opened(Ok(7), || panic!("opened")), Ok(7)));
    }

    fn ended() -> io::Result<()> {
        Err(io::Error::from_raw_os_error(ERROR_INVALID_PARAMETER as i32))
    }

    #[cfg(openblade_agent_lighting)]
    #[test]
    fn the_cheap_check_needs_every_half_and_waits_last() {
        use crate::origin_lifetime::Lifetime;
        let waits = Cell::new(0);
        let count = &waits;
        let wait_with = |result: fn() -> Result<(), ServiceAuthorityError>| {
            move || {
                count.set(count.get() + 1);
                result()
            }
        };
        let state = Cell::new(0);
        let lifetime = Lifetime::default();
        assert!(unchanged_retained(&state, &lifetime, wait_with(|| Ok(()))));
        assert_eq!(waits.get(), 1);
        // A wait that sees the exit, or fails, is a doubt and never a verdict.
        assert!(!unchanged_retained(
            &state,
            &lifetime,
            wait_with(|| Err(ServiceAuthorityError::Retired))
        ));
        assert!(!unchanged_retained(
            &state,
            &lifetime,
            wait_with(|| Err(ServiceAuthorityError::Denied(deny())))
        ));
        assert_eq!(waits.get(), 3);
        // A sticky retired or denied outcome is a doubt without a wait.
        for sticky in [1, 2] {
            state.set(sticky);
            assert!(!unchanged_retained(&state, &lifetime, wait_with(|| Ok(()))));
        }
        // So is an origin whose trust was lost or that was stopped.
        state.set(0);
        let lost = Lifetime::default();
        lost.lose_trust();
        let stopped = Lifetime::default();
        stopped.stop();
        for lifetime in [&lost, &stopped] {
            assert!(!unchanged_retained(&state, lifetime, wait_with(|| Ok(()))));
        }
        assert_eq!(waits.get(), 3, "no wait once the state or lifetime doubts");
    }

    fn scm(state: u32, pid: u32, matches_config: bool) -> crate::scm_identity::ScmEvidence {
        crate::scm_identity::ScmEvidence {
            process_id: pid,
            service_type: SERVICE_WIN32_OWN_PROCESS,
            state,
            matches_config,
        }
    }
    #[test]
    fn initial_pending_stopped_and_restart_are_typed_unavailable() {
        for state in [SERVICE_START_PENDING, SERVICE_STOP_PENDING, SERVICE_STOPPED] {
            assert!(matches!(
                classify_service(scm(state, 0, true), None),
                Err(ServiceAuthorityError::Unavailable)
            ));
            assert!(matches!(
                classify_service(scm(state, 0, false), None),
                Err(ServiceAuthorityError::Denied(_))
            ));
        }
        assert_eq!(
            classify_service(scm(SERVICE_RUNNING, 17, true), None)
                .unwrap_or_else(|_| panic!())
                .get(),
            17
        );
        for (state, pid) in [(SERVICE_RUNNING, 0), (99, 17)] {
            assert!(matches!(
                classify_service(scm(state, pid, true), None),
                Err(ServiceAuthorityError::Denied(_))
            ));
        }
        let mut wrong_type = scm(SERVICE_STOPPED, 0, true);
        wrong_type.service_type = 0x20;
        assert!(matches!(
            classify_service(wrong_type, None),
            Err(ServiceAuthorityError::Denied(_))
        ));
        let query_error: Result<(), ServiceAuthorityError> =
            Err(io::Error::new(io::ErrorKind::NotFound, "SCM query failed").into());
        assert!(matches!(query_error, Err(ServiceAuthorityError::Denied(_))));
    }
    #[test]
    fn retained_stop_pending_waits_original_exit_without_latching_unavailability() {
        let state = Cell::new(0);
        let pid = NonZeroU32::new(17).unwrap();
        assert!(matches!(
            verify_retained(
                &state,
                || Ok(()),
                || classify_service(scm(SERVICE_STOP_PENDING, 17, true), Some(pid))
            ),
            Err(ServiceAuthorityError::Unavailable)
        ));
        assert_eq!(state.get(), 0);
        assert!(matches!(
            verify_retained(
                &state,
                || Err(ServiceAuthorityError::Retired),
                || -> Result<NonZeroU32, ServiceAuthorityError> { panic!("must not reopen") }
            ),
            Err(ServiceAuthorityError::Retired)
        ));
        assert_eq!(state.get(), 1);
        assert!(matches!(
            verify_retained(&state, || panic!("never rebind retired object"), || Ok(pid)),
            Err(ServiceAuthorityError::Retired)
        ));
    }
    #[test]
    fn retained_actual_mismatch_remains_denied_across_pending_running_and_exit() {
        let state = Cell::new(0);
        let pid = NonZeroU32::new(17).unwrap();
        assert!(matches!(
            verify_retained(
                &state,
                || Ok(()),
                || classify_service(scm(SERVICE_RUNNING, 18, true), Some(pid))
            ),
            Err(ServiceAuthorityError::Denied(_))
        ));
        assert_eq!(state.get(), 2);
        assert!(matches!(
            verify_retained(
                &state,
                || Err(ServiceAuthorityError::Retired),
                || classify_service(scm(SERVICE_RUNNING, 17, true), Some(pid))
            ),
            Err(ServiceAuthorityError::Denied(_))
        ));
    }
}
