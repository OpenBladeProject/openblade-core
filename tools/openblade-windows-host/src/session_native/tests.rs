use std::path::Path;

use std::cell::RefCell;

use super::{exit::Owned, token::ProcessTokenEvidence, *};

/// A folder of this test's own, removed with it.
#[cfg(openblade_agent_endpoint)]
pub(super) struct Scratch(std::path::PathBuf);

#[cfg(openblade_agent_endpoint)]
impl Scratch {
    pub(super) fn new(name: &str) -> Self {
        use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "openblade-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

#[cfg(openblade_agent_endpoint)]
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn token() -> ProcessTokenEvidence {
    ProcessTokenEvidence {
        sid: "S-1-5-21-1-2-3-1001".into(),
        token_session: 3,
        process_session: 3,
        primary: true,
        elevated: false,
    }
}

#[test]
fn only_the_signed_in_users_own_process_token_is_admitted() {
    admit_token(&token(), 3).unwrap();
    let cases: [fn(&mut ProcessTokenEvidence); 7] = [
        |t| t.elevated = true,
        |t| t.primary = false,
        |t| t.token_session = 0,
        |t| t.token_session += 1,
        |t| t.sid = "S-1-5-18".into(),
        |t| t.sid = "S-1-5-19".into(),
        |t| t.sid = "S-1-5-20".into(),
    ];
    for change in cases {
        let mut evidence = token();
        change(&mut evidence);
        let error = admit_token(&evidence, 3).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }
    // Session 0, and a sign-in other than the one Origin was acquired in.
    let mut service = token();
    service.token_session = 0;
    service.process_session = 0;
    for (evidence, origin_session) in [(service, 0), (token(), 4)] {
        assert!(admit_token(&evidence, origin_session).is_err());
    }
}

#[test]
fn the_evidence_is_read_from_this_process() {
    let evidence = token::process_token_evidence().unwrap();
    assert!(evidence.primary);
    assert!(evidence.sid.starts_with("S-1-"));
    assert_eq!(evidence.token_session, evidence.process_session);
}

struct RestartLog<'a>(&'a RefCell<Vec<&'static str>>);

impl restart::Api for RestartLog<'_> {
    fn register(&self, _: Option<&[u16]>, _: u32) -> i32 {
        self.0.borrow_mut().push("register");
        0
    }

    fn unregister(&self) -> i32 {
        self.0.borrow_mut().push("unregister");
        0
    }
}

#[test]
fn a_restart_is_registered_only_once_the_lease_is_held() {
    let log = RefCell::new(Vec::new());
    let refused = become_the_agent(
        || Err::<(), _>(exit::Failure::Quiet(Owned::StopEndpoint(183))),
        RestartLog(&log),
    );
    assert!(matches!(refused, Err(exit::Failure::Quiet(_))));
    assert!(log.borrow().is_empty());
    let held = become_the_agent(
        || {
            log.borrow_mut().push("lease");
            Ok(())
        },
        RestartLog(&log),
    );
    assert!(held.is_ok());
    assert_eq!(*log.borrow(), ["lease", "register"]);
}

mod working_directory {
    use std::path::PathBuf;

    use super::*;

    const INSTALL: &str = r"C:\Program Files\OpenBlade";

    fn bind(
        current: io::Result<PathBuf>,
        parent: Option<&str>,
        set_result: io::Result<()>,
    ) -> (io::Result<()>, Vec<PathBuf>) {
        let set = RefCell::new(Vec::new());
        let result = bind_working_directory(current, parent.map(Path::new), |path| {
            set.borrow_mut().push(path.to_owned());
            set_result
        });
        (result, set.into_inner())
    }

    #[test]
    fn the_sign_in_action_directory_is_left_alone() {
        let (result, set) = bind(Ok(INSTALL.into()), Some(INSTALL), Ok(()));
        result.unwrap();
        assert!(set.is_empty());
    }

    // Windows Application Restart cannot set a working directory, so a restarted
    // Agent starts anywhere. It is admitted by Origin, and then bound to the
    // verified install directory instead of being refused.
    #[test]
    fn a_restarted_agent_is_bound_to_the_verified_install_directory() {
        for current in [
            Ok(PathBuf::from(r"C:\Windows\System32")),
            Ok(PathBuf::from(r"C:\Users\Public")),
            Err(io::ErrorKind::NotFound.into()),
        ] {
            let (result, set) = bind(current, Some(INSTALL), Ok(()));
            result.unwrap();
            assert_eq!(set, [PathBuf::from(INSTALL)]);
        }
    }

    #[test]
    fn an_unbindable_or_unknown_install_directory_is_denied() {
        let (result, _) = bind(
            Ok(r"C:\Elsewhere".into()),
            Some(INSTALL),
            Err(io::ErrorKind::NotFound.into()),
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        let (result, set) = bind(Ok(INSTALL.into()), None, Ok(()));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert!(set.is_empty());
    }
}
