//! The device file stays bound to fresh admissions of its endpoint.
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

use openblade_platform_windows::snap_tap::driver::{
    native::OpenFault, protocol::Purpose, transport::Fault,
};

use super::*;
use crate::session_native::keyboard_driver::admission::{
    Evidence, Snapshot, Undiscovered, evaluate,
    tests::{Captures, rows, snapshot},
};

fn clean() -> Snapshot {
    snapshot(rows().find(|row| row[0] == "clean-02E0").unwrap()[1])
}

fn replaced(clean: &Snapshot) -> Snapshot {
    Snapshot {
        common: Evidence {
            identity: Some("RZCOMMON-UPDATED".to_owned()),
            ..clean.common.clone()
        },
        ..clean.clone()
    }
}

/// A device file that, as `NativeIo` does, asks its admission before a
/// mutation.
struct Recorded {
    is_current: Box<dyn FnMut() -> bool>,
}

impl Recorded {
    fn mutate(&mut self) -> Result<(), Fault> {
        if (self.is_current)() {
            Ok(())
        } else {
            Err(Fault::AdmissionChanged)
        }
    }
}

fn captures(snapshots: Vec<Result<Snapshot, Undiscovered>>) -> Captures {
    Captures(VecDeque::from(snapshots))
}

#[test]
fn the_guardian_admits_its_endpoint_afresh_before_every_write() {
    let clean = clean();
    let endpoint = evaluate(&clean).unwrap();
    let opened_path = Rc::new(RefCell::new(String::new()));
    let path = Rc::clone(&opened_path);
    let mut io = open(
        captures(vec![
            // The open's own two admissions.
            Ok(clean.clone()),
            Ok(clean.clone()),
            // A first write, then the driver package is replaced.
            Ok(clean.clone()),
            Ok(replaced(&clean)),
            Err(Undiscovered),
        ]),
        &endpoint,
        |opened, mut is_current| {
            *path.borrow_mut() = opened.to_owned();
            assert!(is_current() && is_current());
            Ok(Recorded { is_current })
        },
    )
    .unwrap();
    assert_eq!(*opened_path.borrow(), endpoint.path);
    assert_eq!(io.mutate(), Ok(()));
    assert_eq!(io.mutate(), Err(Fault::AdmissionChanged));
    assert_eq!(io.mutate(), Err(Fault::AdmissionChanged));
}

#[test]
fn the_guardian_is_a_transport_of_its_purpose() {
    let clean = clean();
    let endpoint = evaluate(&clean).unwrap();
    for purpose in [Purpose::SnapTap, Purpose::FunctionRow, Purpose::Combined] {
        let guardian = guardian(
            captures(vec![Ok(clean.clone()), Ok(clean.clone())]),
            &endpoint,
            purpose,
            |_, mut is_current| {
                assert!(is_current() && is_current());
                Ok(Recorded { is_current })
            },
        )
        .unwrap();
        assert_eq!(guardian.purpose(), purpose);
    }
}

#[test]
fn an_open_refusal_keeps_its_native_error() {
    let endpoint = evaluate(&clean()).unwrap();
    let refused = |fault| {
        open::<_, Recorded>(captures(vec![]), &endpoint, |_, _| Err(fault))
            .map(|_| ())
            .unwrap_err()
    };
    assert_eq!(refused(OpenFault::Win32(5)).native_error, Some(5));
    assert_eq!(refused(OpenFault::AdmissionChanged).native_error, None);
}

impl openblade_platform_windows::snap_tap::driver::transport::Io for Recorded {
    fn request(
        &mut self,
        _code: u32,
        _input: &[u8],
        _output: usize,
        _timeout_ms: u32,
        _read_only: bool,
        _can_submit: Option<openblade_platform_windows::snap_tap::driver::transport::Check<'_>>,
    ) -> Result<Option<Vec<u8>>, Fault> {
        Err(Fault::Deferred)
    }

    fn close(&mut self) -> Result<(), Fault> {
        Ok(())
    }
}
