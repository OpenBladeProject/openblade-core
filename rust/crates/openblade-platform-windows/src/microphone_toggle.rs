//! The default microphone's mute toggle for the current user's Session Agent:
//! managed `WindowsSpecialKeyInputSender.ToggleMicrophoneMute`.
//!
//! Windows keeps one default capture endpoint per role, and they may be
//! different devices. The toggle reads each distinct one, sets every one to the
//! opposite of the first one's state and reads each back. When one refuses or
//! does not keep the state, every endpoint is set back to what it was before,
//! best effort, and the toggle fails. It is never tried again.
//!
//! The calls run in the multithreaded apartment of the calling thread, which
//! must be one the caller owns: Core Audio can take as long as it likes.
use crate::core_audio::{
    Apartment, CAPTURE, COMMUNICATIONS, CONSOLE, Code, Device, EndpointVolume, Enumerator,
    MULTIMEDIA,
};

/// Why the microphone was not toggled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToggleFailure {
    /// Windows reports no default microphone for any role.
    NoMicrophone,
    /// A Core Audio call failed with this `HRESULT`.
    Failed(u32),
    /// An endpoint did not keep the requested state.
    NotRetained,
}

impl From<Code> for ToggleFailure {
    fn from(code: Code) -> Self {
        Self::Failed(code)
    }
}

/// Core Audio's default capture endpoints, scripted in tests.
trait Microphones {
    type Device;
    type Endpoint;
    /// The default endpoint of `role`, or `None` when there is none.
    fn default_device(&self, role: i32) -> Result<Option<Self::Device>, Code>;
    fn id(&self, device: &Self::Device) -> Result<String, Code>;
    fn open(&self, device: &Self::Device) -> Result<Self::Endpoint, Code>;
    fn muted(&self, endpoint: &Self::Endpoint) -> Result<bool, Code>;
    fn set_muted(&self, endpoint: &Self::Endpoint, muted: bool) -> Result<(), Code>;
}

impl Microphones for Enumerator {
    type Device = Device;
    type Endpoint = EndpointVolume;

    fn default_device(&self, role: i32) -> Result<Option<Device>, Code> {
        self.default_endpoint(CAPTURE, role)
    }

    fn id(&self, device: &Device) -> Result<String, Code> {
        device.id()
    }

    fn open(&self, device: &Device) -> Result<EndpointVolume, Code> {
        device.volume()
    }

    fn muted(&self, endpoint: &EndpointVolume) -> Result<bool, Code> {
        endpoint.muted()
    }

    fn set_muted(&self, endpoint: &EndpointVolume, muted: bool) -> Result<(), Code> {
        endpoint.set_muted(muted)
    }
}

/// Toggle the default microphone of every role.
pub fn toggle_microphone() -> Result<(), ToggleFailure> {
    let _apartment = Apartment::enter()?;
    toggle(&Enumerator::create()?)
}

/// Managed `DefaultCaptureRoles`.
const ROLES: [i32; 3] = [CONSOLE, MULTIMEDIA, COMMUNICATIONS];

fn toggle<M: Microphones>(microphones: &M) -> Result<(), ToggleFailure> {
    let mut ids: Vec<String> = Vec::with_capacity(ROLES.len());
    let mut endpoints = Vec::with_capacity(ROLES.len());
    for role in ROLES {
        let Some(device) = microphones.default_device(role)? else {
            continue;
        };
        let id = microphones.id(&device)?;
        if ids.iter().any(|known| known.eq_ignore_ascii_case(&id)) {
            continue;
        }
        let endpoint = microphones.open(&device)?;
        let muted = microphones.muted(&endpoint)?;
        ids.push(id);
        endpoints.push((endpoint, muted));
    }
    let target = !endpoints.first().ok_or(ToggleFailure::NoMicrophone)?.1;
    let applied = apply(microphones, &endpoints, target);
    if applied.is_err() {
        for (endpoint, muted) in &endpoints {
            // The first failure is the one to report; an endpoint that is gone
            // has nothing left to restore.
            let _ = microphones.set_muted(endpoint, *muted);
        }
    }
    applied
}

fn apply<M: Microphones>(
    microphones: &M,
    endpoints: &[(M::Endpoint, bool)],
    target: bool,
) -> Result<(), ToggleFailure> {
    for (endpoint, _) in endpoints {
        microphones.set_muted(endpoint, target)?;
    }
    for (endpoint, _) in endpoints {
        if microphones.muted(endpoint)? != target {
            return Err(ToggleFailure::NotRetained);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    const GONE: Code = 0x8889_0004;

    /// Up to three roles' devices by index, their state and what each call does.
    /// No test reaches Core Audio.
    #[derive(Default)]
    struct Scripted {
        roles: [Option<usize>; 3],
        ids: Vec<&'static str>,
        muted: RefCell<Vec<bool>>,
        /// A role whose lookup fails.
        lookup_fails: Option<i32>,
        /// A device whose id, open, or state read fails.
        id_fails: Option<usize>,
        open_fails: Option<usize>,
        read_fails: Option<usize>,
        /// A device that refuses the first write of `target`.
        refuses: Option<usize>,
        /// A device that accepts a write and keeps its old state.
        ignores: Option<usize>,
        calls: RefCell<Vec<String>>,
    }

    fn scripted(roles: [Option<usize>; 3], ids: &[&'static str], muted: &[bool]) -> Scripted {
        Scripted {
            roles,
            ids: ids.to_vec(),
            muted: RefCell::new(muted.to_vec()),
            ..Scripted::default()
        }
    }

    impl Scripted {
        fn call(&self, call: String) {
            self.calls.borrow_mut().push(call);
        }

        fn writes(&self) -> Vec<String> {
            self.calls
                .borrow()
                .iter()
                .filter(|call| call.starts_with("set"))
                .cloned()
                .collect()
        }
    }

    impl Microphones for Scripted {
        type Device = usize;
        type Endpoint = usize;

        fn default_device(&self, role: i32) -> Result<Option<usize>, Code> {
            if self.lookup_fails == Some(role) {
                return Err(GONE);
            }
            Ok(self.roles[role as usize])
        }

        fn id(&self, device: &usize) -> Result<String, Code> {
            if self.id_fails == Some(*device) {
                return Err(GONE);
            }
            Ok(self.ids[*device].to_owned())
        }

        fn open(&self, device: &usize) -> Result<usize, Code> {
            if self.open_fails == Some(*device) {
                return Err(GONE);
            }
            self.call(format!("open {device}"));
            Ok(*device)
        }

        fn muted(&self, endpoint: &usize) -> Result<bool, Code> {
            if self.read_fails == Some(*endpoint) {
                return Err(GONE);
            }
            Ok(self.muted.borrow()[*endpoint])
        }

        fn set_muted(&self, endpoint: &usize, muted: bool) -> Result<(), Code> {
            self.call(format!("set {endpoint} {muted}"));
            if self.refuses == Some(*endpoint) {
                return Err(GONE);
            }
            if self.ignores != Some(*endpoint) {
                self.muted.borrow_mut()[*endpoint] = muted;
            }
            Ok(())
        }
    }

    #[test]
    fn one_microphone_of_every_role_is_opened_once_and_toggled() {
        for before in [false, true] {
            // Endpoint ids compare without case, as managed's set does.
            let script = scripted(
                [Some(0), Some(1), Some(0)],
                &["{0.0.1}.{ab}", "{0.0.1}.{AB}"],
                &[before, before],
            );
            assert_eq!(toggle(&script), Ok(()));
            assert_eq!(
                *script.calls.borrow(),
                ["open 0".to_owned(), format!("set 0 {}", !before)]
            );
        }
    }

    #[test]
    fn every_distinct_microphone_takes_the_opposite_of_the_first() {
        let script = scripted(
            [Some(0), Some(1), Some(2)],
            &["a", "b", "c"],
            &[false, true, false],
        );
        assert_eq!(toggle(&script), Ok(()));
        assert_eq!(*script.muted.borrow(), [true, true, true]);
        assert_eq!(script.writes(), ["set 0 true", "set 1 true", "set 2 true"]);
    }

    #[test]
    fn a_role_without_a_microphone_is_skipped() {
        let script = scripted([None, None, Some(0)], &["a"], &[true]);
        assert_eq!(toggle(&script), Ok(()));
        assert_eq!(*script.muted.borrow(), [false]);
        let none = scripted([None; 3], &[], &[]);
        assert_eq!(toggle(&none), Err(ToggleFailure::NoMicrophone));
    }

    #[test]
    fn nothing_is_written_when_an_endpoint_cannot_be_read() {
        type Break = fn(&mut Scripted);
        let breaks: [Break; 4] = [
            |script| script.lookup_fails = Some(COMMUNICATIONS),
            |script| script.id_fails = Some(1),
            |script| script.open_fails = Some(1),
            |script| script.read_fails = Some(1),
        ];
        for (index, broken) in breaks.into_iter().enumerate() {
            let mut script = scripted([Some(0), Some(1), None], &["a", "b"], &[false, false]);
            broken(&mut script);
            assert_eq!(toggle(&script), Err(ToggleFailure::Failed(GONE)), "{index}");
            assert!(script.writes().is_empty(), "{index}");
        }
    }

    #[test]
    fn a_refused_write_restores_every_microphone_and_fails() {
        let mut script = scripted([Some(0), Some(1), None], &["a", "b"], &[false, true]);
        script.refuses = Some(1);
        assert_eq!(toggle(&script), Err(ToggleFailure::Failed(GONE)));
        assert_eq!(*script.muted.borrow(), [false, true]);
        assert_eq!(
            script.writes(),
            ["set 0 true", "set 1 true", "set 0 false", "set 1 true"]
        );
    }

    #[test]
    fn a_state_that_was_not_kept_restores_every_microphone_and_fails() {
        let mut script = scripted([Some(0), Some(1), None], &["a", "b"], &[false, false]);
        script.ignores = Some(1);
        assert_eq!(toggle(&script), Err(ToggleFailure::NotRetained));
        assert_eq!(*script.muted.borrow(), [false, false]);
        assert_eq!(
            script.writes(),
            ["set 0 true", "set 1 true", "set 0 false", "set 1 false"]
        );
    }
}
