//! The Service's real cleanup admission (`CleanupGuard`) in the rigs. Only
//! the loaded origin's evidence and the Windows suppliers come from the test;
//! the trust forms, the artifact, the fence and their order are production's.
//! Stop revokes live trust before its cleanup is captured, so a check that
//! asks for the wrong form refuses here, and in every test of an owned Stop.
use super::*;
use crate::installed::readiness::{
    mailbox_read::{INSTALLATION_LOST, owned_stop_admission},
    thermal_native::{CleanupGuard, CleanupSuppliers, Denial},
};
use crate::loaded_origin::{MUTATION_CAPABILITIES, TrustedOrigin};
use crate::origin_lifetime::{Lifecycle, Lifetime};
use openblade_platform_windows::controller_presence::admission::Presence;

/// `CleanupGuard::capture` over the rig's `custody`, as `Runtime::native`
/// wires it: the lifetime its Stop revokes, its lifecycle and its scripted
/// Windows. `passed` is the custody the release holds.
pub(super) fn capture_cleanup(
    custody: Arc<Custody>,
    passed: Arc<dyn ReadCustody>,
    scope: CleanupScope,
) -> io::Result<Arc<dyn Cleanup>> {
    Ok(capture(Evidence::intact(custody), passed, scope)?)
}
fn capture(
    evidence: Evidence,
    passed: Arc<dyn ReadCustody>,
    scope: CleanupScope,
) -> io::Result<Arc<CleanupGuard>> {
    let suppliers = Box::new(ScriptedWindows(evidence.custody.clone()));
    CleanupGuard::capture_over(Arc::new(evidence), passed, scope, suppliers)
}

/// What a loaded origin reads from its package, process and SCM.
struct Evidence {
    custody: Arc<Custody>,
    capabilities: &'static str,
    committed: bool,
    // Runs at each reading of the package, process and SCM, counted from 1.
    read: Box<dyn Fn(usize) -> io::Result<()> + Send + Sync>,
    reads: AtomicUsize,
}
impl Evidence {
    fn intact(custody: Arc<Custody>) -> Self {
        Self::reading(custody, |_| Ok(()))
    }
    fn reading(
        custody: Arc<Custody>,
        read: impl Fn(usize) -> io::Result<()> + Send + Sync + 'static,
    ) -> Self {
        Self {
            custody,
            capabilities: MUTATION_CAPABILITIES,
            committed: true,
            read: Box::new(read),
            reads: AtomicUsize::new(0),
        }
    }
}
impl TrustedOrigin for Evidence {
    fn lifetime(&self) -> &Lifetime {
        &self.custody.origin
    }
    fn lifecycle(&self) -> &Lifecycle {
        &self.custody.lifecycle
    }
    fn verify_evidence(&self) -> io::Result<()> {
        (self.read)(self.reads.fetch_add(1, Ordering::AcqRel) + 1)
    }
    fn service_identity(&self) -> io::Result<Vec<u8>> {
        let header = "OpenBlade.NativeArtifact.v2";
        let fields = "artifact\n2\n3\n4\n5\n6\n7";
        Ok(format!("{header}\n{fields}\n{}\n", self.capabilities).into_bytes())
    }
    fn package_committed(&self) -> io::Result<bool> {
        Ok(self.committed)
    }
    fn package_mapping(&self) -> io::Result<Vec<u8>> {
        Ok(Vec::new())
    }
}

/// The rig's Windows: its AC line status, its controllers, `fresh_refuse` for
/// an inventory that cannot be taken and `fatal_health` for a poisoned one.
struct ScriptedWindows(Arc<Custody>);
impl CleanupSuppliers for ScriptedWindows {
    fn on_battery(&self) -> Option<bool> {
        self.0.on_battery()
    }
    fn controllers(&self) -> Option<Presence> {
        let custody = &self.0;
        custody.stall_owned_stop();
        if custody.fresh_refuse.load(Ordering::Acquire) || self.verify_health().is_err() {
            return None;
        }
        Some(if custody.controller.load(Ordering::Acquire) {
            Presence::Controller
        } else {
            Presence::Absent
        })
    }
    fn verify_health(&self) -> io::Result<()> {
        self.0.verify_controllers()
    }
}

fn custody() -> Arc<Custody> {
    Custody::new(&Fixture::new())
}
/// Captures `scope` over evidence that fails at every reading, which the
/// origin's trust must refuse before it takes one.
fn assert_refused_unread(custody: &Arc<Custody>, scope: CleanupScope) {
    let reads = Arc::new(AtomicUsize::new(0));
    let counted = reads.clone();
    let evidence = Evidence::reading(custody.clone(), move |_| {
        counted.fetch_add(1, Ordering::AcqRel);
        Err(io::ErrorKind::PermissionDenied.into())
    });
    assert!(capture(evidence, custody.clone(), scope).is_err());
    assert_eq!(reads.load(Ordering::Acquire), 0);
}

/// The owned Stop's guard is captured and authorizes after Stop has revoked
/// live trust, and neither before Stop nor once trust is lost.
#[test]
fn an_owned_stop_captures_its_cleanup_after_the_stop_and_only_then() {
    let custody = custody();
    let captured = || {
        capture(
            Evidence::intact(custody.clone()),
            custody.clone(),
            CleanupScope::OwnedStop,
        )
    };
    assert!(captured().is_err(), "live");
    custody.origin.stop();
    let guard = captured().unwrap();
    assert_eq!(
        guard.authorize(),
        ReadCustody::authorize_owned_stop(&*custody)
    );
    assert!(guard.authorize().is_some());
    custody.origin.lose_trust();
    assert_eq!(guard.authorize(), None);
    assert!(captured().is_err(), "lost");
}

/// A capture in a form the origin does not hold reads no evidence, so
/// evidence that would fail cannot cost the trust it does hold.
#[test]
fn a_refused_form_reads_no_evidence_and_costs_no_trust() {
    let custody = custody();
    assert_refused_unread(&custody, CleanupScope::OwnedStop);
    assert!(custody.origin.verify().is_ok());
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    {
        let (custody, scope) = low_power::suspended();
        custody.origin.stop();
        assert_refused_unread(&custody, scope);
        assert!(custody.origin.verify_owned_stop().is_ok());
    }
}

/// Trust, artifact, commitment, Windows and the pinned epoch each refuse an
/// owned Stop's capture on their own.
#[test]
fn each_missing_proof_refuses_an_owned_stop_capture() {
    let refused = |change: &dyn Fn(&mut Evidence)| {
        let custody = custody();
        custody.origin.stop();
        let mut evidence = Evidence::intact(custody.clone());
        change(&mut evidence);
        capture(evidence, custody, CleanupScope::OwnedStop)
            .err()
            .map(|error| error.to_string())
    };
    let plain = Some(Denial::Admission.error().to_string());
    assert_eq!(refused(&|_| {}), None);
    assert!(refused(&|e| e.capabilities = "private-service-custody-v1").is_some());
    assert_eq!(refused(&|e| e.committed = false), plain);
    assert_eq!(
        refused(&|e| e.custody.port.lock().unwrap().windows_on_battery = Some(None)),
        plain
    );
    assert_eq!(
        refused(&|e| e.custody.fresh_refuse.store(true, Ordering::Release)),
        plain
    );
    assert_eq!(
        refused(&|e| e.custody.controller.store(true, Ordering::Release)),
        Some(Denial::CompetingController.error().to_string())
    );
    let custody = custody();
    custody.origin.stop();
    let evidence = Evidence::intact(custody.clone());
    let guard = capture(evidence, custody.clone(), CleanupScope::OwnedStop).unwrap();
    custody.lifecycle.ingress(14, 7);
    assert_eq!(guard.authorize(), None, "a later session notice");
}

/// An owned Stop's cleanup in flight keeps the admission it was captured with
/// through a notice that changes nothing, and none through a new power source
/// or a suspend. The capture samples the source first, so a change Windows
/// made before it is no change since.
#[test]
fn an_owned_stop_in_flight_passes_a_notice_that_changes_nothing() {
    use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT as POWER;
    const SESSION_LOGOFF: (u32, u32) = (14, 6);
    const STATUS: (u32, u32) = (POWER, 10);
    const SUSPEND: (u32, u32) = (POWER, 4);
    for (source, (code, event), carried) in [
        (1, SESSION_LOGOFF, true),
        (1, STATUS, true),
        (2, STATUS, false),
        (1, SUSPEND, false),
    ] {
        let custody = custody();
        custody.lifecycle.observe_power_kind(Some(2));
        custody.port.lock().unwrap().windows_on_battery = Some(Some(true));
        custody.origin.stop();
        let evidence = Evidence::intact(custody.clone());
        let guard = capture(evidence, custody.clone(), CleanupScope::OwnedStop).unwrap();
        let captured = guard.authorize();
        assert!(captured.is_some());
        guard.enter_flight();
        custody.lifecycle.observe_power_kind(Some(source));
        custody.lifecycle.ingress(code, event);
        let expected = captured.filter(|_| carried);
        assert_eq!(guard.authorize(), expected, "{source}: {code}/{event}");
    }
}

/// Evidence that fails at any reading of an owned Stop's capture refuses it
/// and ends the trust, so no later capture of that Stop is admitted.
#[test]
fn evidence_lost_inside_an_owned_stop_capture_ends_the_trust() {
    // The artifact's reading, then the admission's two and its commitment.
    for lost in 1..=4 {
        let custody = custody();
        custody.origin.stop();
        let evidence = Evidence::reading(custody.clone(), move |read| {
            if read == lost {
                Err(io::ErrorKind::PermissionDenied.into())
            } else {
                Ok(())
            }
        });
        assert!(capture(evidence, custody.clone(), CleanupScope::OwnedStop).is_err());
        assert!(custody.origin.verify_owned_stop().is_err(), "{lost}");
        let evidence = Evidence::intact(custody.clone());
        assert!(capture(evidence, custody, CleanupScope::OwnedStop).is_err());
    }
}

/// The original custody's owned-Stop admission runs on the same trust form.
/// Before Stop, and while the package is uncommitted, it refuses without
/// latching the custody revoked; lost evidence latches it.
#[test]
fn the_original_custody_admits_an_owned_stop_on_its_own_trust() {
    let custody = custody();
    let proof = ReadAdmission {
        lifecycle: 0,
        generation: [9; 32],
    };
    let state = AtomicU8::new(0);
    let admitted = |evidence: Evidence| owned_stop_admission(&state, &evidence, proof);
    let intact = || Evidence::intact(custody.clone());
    assert_eq!(admitted(intact()), None, "live");
    custody.origin.stop();
    let expected = ReadAdmission {
        lifecycle: custody.lifecycle.active().unwrap(),
        ..proof
    };
    assert_eq!(admitted(intact()), Some(expected));
    let mut uncommitted = intact();
    uncommitted.committed = false;
    assert_eq!(admitted(uncommitted), None);
    assert_eq!(state.load(Ordering::Acquire), 0);
    // The mapping's reading, after the trust's and the commitment's.
    let lost = Evidence::reading(custody.clone(), |read| {
        if read == 3 {
            Err(io::ErrorKind::PermissionDenied.into())
        } else {
            Ok(())
        }
    });
    assert_eq!(admitted(lost), None);
    assert_eq!(state.load(Ordering::Acquire), INSTALLATION_LOST);
    assert_eq!(admitted(intact()), None);
}

#[cfg(feature = "service-keyboard-driver-mode-v1")]
mod low_power {
    use super::*;
    use crate::installed::readiness::mailbox_read::cleanup_admission;
    use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT as POWER;

    pub(super) fn suspended() -> (Arc<Custody>, CleanupScope) {
        let custody = custody();
        custody.lifecycle.ingress(POWER, 4);
        let generation = custody.lifecycle.low_power().unwrap().generation;
        (custody, CleanupScope::LowPower { generation })
    }

    /// Every cleanup of a running Service, each with a custody that admits it:
    /// a suspend's, and the exits of owned HyperBoost at a display-off and for
    /// a pad that left, which a clear gate admits.
    fn live() -> Vec<(Arc<Custody>, CleanupScope)> {
        #[allow(unused_mut)]
        let mut live = vec![suspended()];
        #[cfg(all(
            feature = "service-hyperboost-v1",
            feature = "service-lighting-policy-v1",
            feature = "service-profile-triggers-v1"
        ))]
        live.push(resumed(|generation| CleanupScope::DisplayOff {
            generation,
        }));
        #[cfg(all(feature = "service-hyperboost-v1", feature = "service-cooling-pad-v1"))]
        live.push(resumed(|generation| CleanupScope::PadLeft { generation }));
        live
    }
    #[cfg(all(
        feature = "service-hyperboost-v1",
        any(
            all(
                feature = "service-lighting-policy-v1",
                feature = "service-profile-triggers-v1"
            ),
            feature = "service-cooling-pad-v1"
        )
    ))]
    fn resumed(scope: fn(u64) -> CleanupScope) -> (Arc<Custody>, CleanupScope) {
        let (custody, _) = suspended();
        custody.lifecycle.ingress(POWER, 18);
        let generation = custody.lifecycle.low_power().unwrap().generation;
        (custody, scope(generation))
    }

    /// A running Service's cleanup needs live trust, which Stop ends.
    #[test]
    fn a_running_services_cleanup_needs_live_trust() {
        for (custody, scope) in live() {
            let captured = || capture(Evidence::intact(custody.clone()), custody.clone(), scope);
            let guard = captured().unwrap();
            assert!(guard.authorize().is_some(), "{scope:?}");
            custody.origin.stop();
            assert_eq!(guard.authorize(), None, "{scope:?}");
            assert!(captured().is_err(), "{scope:?}");
        }
    }

    /// A Stop that lands inside any reading of a suspend's capture refuses
    /// it and leaves the owned Stop its own trust, whose cleanup the gate
    /// admits once the suspend has ended.
    #[test]
    fn a_stop_inside_a_suspend_capture_leaves_the_owned_stop_its_trust() {
        for stop in 1..=4 {
            let (custody, scope) = suspended();
            let stopping = custody.clone();
            let evidence = Evidence::reading(custody.clone(), move |read| {
                if read == stop {
                    stopping.origin.stop();
                }
                Ok(())
            });
            assert!(capture(evidence, custody.clone(), scope).is_err(), "{stop}");
            assert!(custody.origin.verify_owned_stop().is_ok(), "{stop}");
            let owned = || {
                let evidence = Evidence::intact(custody.clone());
                capture(evidence, custody.clone(), CleanupScope::OwnedStop)
            };
            assert!(owned().is_err(), "{stop}: the gate");
            custody.lifecycle.ingress(POWER, 18);
            assert!(owned().unwrap().authorize().is_some(), "{stop}");
        }
    }

    /// The original custody's admission of a suspend's cleanup runs on the
    /// scope's own trust: Stop ends it and latches nothing, and an exit in
    /// flight keeps it.
    #[test]
    fn the_original_custody_admits_a_suspend_on_its_scopes_trust() {
        let (custody, scope) = suspended();
        let proof = ReadAdmission {
            lifecycle: 0,
            generation: [9; 32],
        };
        let state = AtomicU8::new(0);
        let admitted =
            |scope| cleanup_admission(&state, &Evidence::intact(custody.clone()), scope, proof);
        let expected = ReadAdmission {
            lifecycle: scope.fence(&custody.lifecycle).unwrap(),
            ..proof
        };
        assert_eq!(admitted(scope), Some(expected));
        custody.origin.stop();
        assert_eq!(admitted(scope), None);
        #[cfg(all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        ))]
        assert_eq!(admitted(scope.in_flight()), Some(expected));
        assert_eq!(state.load(Ordering::Acquire), 0);
    }

    /// An exit in flight carries a suspend's admission through Stop and not
    /// through lost trust.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    #[test]
    fn an_exit_in_flight_keeps_its_admission_through_stop() {
        let (custody, scope) = suspended();
        let guard = capture(Evidence::intact(custody.clone()), custody.clone(), scope).unwrap();
        assert!(guard.authorize_in_flight().is_some());
        custody.origin.stop();
        assert_eq!(guard.authorize(), None);
        assert!(guard.authorize_in_flight().is_some());
        custody.origin.lose_trust();
        assert_eq!(guard.authorize_in_flight(), None);
    }

    /// Only a guard captured at its own boundary goes in flight: nothing is
    /// captured in that scope, before Stop or after it.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    #[test]
    fn no_cleanup_is_captured_in_flight() {
        let (custody, scope) = suspended();
        let captured = |scope| capture(Evidence::intact(custody.clone()), custody.clone(), scope);
        assert!(captured(scope).is_ok());
        assert!(captured(scope.in_flight()).is_err(), "live");
        custody.origin.stop();
        assert!(captured(scope.in_flight()).is_err(), "stopped");
    }

    /// The exits a clear gate admits compare their own gate generation, in
    /// flight or not, which `InFlight` never replaces: a user's return more
    /// than two seconds after the resume opens a new one and ends them, while
    /// a power status or a lock does not. The guard refuses them by itself.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-lighting-policy-v1",
        feature = "service-profile-triggers-v1"
    ))]
    #[test]
    fn a_late_user_return_ends_an_exit_in_flight_at_a_clear_gate() {
        /// Admits every cleanup at the fence it was pinned at, so only the
        /// guard's own checks can refuse.
        struct Admitting(ReadAdmission);
        impl ReadCustody for Admitting {
            fn unclean_end(
                &self,
            ) -> Option<crate::installed::readiness::ownership::durable::continuity::Unclean>
            {
                None
            }
            fn authorize(&self) -> Option<ReadAdmission> {
                None
            }
            fn authorize_cleanup(&self, _: CleanupScope) -> Option<ReadAdmission> {
                Some(self.0)
            }
            fn revoke(&self) {}
            fn retire(&self) -> io::Result<()> {
                Ok(())
            }
            fn confirm_drained(&self) -> io::Result<()> {
                Ok(())
            }
        }
        const SECOND: i64 = 10_000_000;
        for (custody, scope) in live().into_iter().skip(1) {
            let evidence = Evidence::intact(custody.clone());
            let admitting = Admitting(ReadCustody::authorize_cleanup(&*custody, scope).unwrap());
            let guard = capture(evidence, Arc::new(admitting), scope).unwrap();
            guard.enter_flight();
            custody.lifecycle.ingress(POWER, 10);
            custody.lifecycle.ingress(14, 7);
            assert!(guard.authorize_in_flight().is_some(), "{scope:?}");
            let resumed = custody.lifecycle.low_power().unwrap();
            let returned = resumed.timestamp + 3 * SECOND;
            custody.lifecycle.ingress_at(POWER, 7, returned);
            let now = custody.lifecycle.low_power().unwrap();
            assert_eq!(now.generation, resumed.generation + 2);
            assert_eq!(guard.authorize(), None, "{scope:?}");
            assert_eq!(guard.authorize_in_flight(), None, "{scope:?}");
        }
    }
}
