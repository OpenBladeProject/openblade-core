//! The closed request set on the trusted, model-bound RzCommon keyboard
//! endpoint (managed `RazerSnapTapDriverTransport`), over an injected device
//! file (`Io`). The transport encodes and checks every record itself: it
//! sets only the purpose's own hook records, clears only the fixed clear
//! records, and never disables the hook flag, whose aggregate transition
//! resets unrelated held keyboard and mouse output; a subscription ends by
//! closing its file.
use super::protocol::{
    self, CLEAR_HOOK_LENGTH, ENUM_TERMINAL_ERROR, HOOK_RECORD_LENGTH, HookRecord, Input,
    MAXIMUM_HOOKS, NOTIFICATION_LENGTH, Purpose, Stroke,
};

/// A request that did not complete.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    /// The submission check refused before submission (managed
    /// `KeyboardSubmissionDeferredException`): nothing was sent.
    Deferred,
    /// The device file's admission changed before a mutation; nothing was
    /// sent.
    AdmissionChanged,
    /// The request failed with this Win32 error.
    Win32(u32),
    /// A mutation outlived its timeout and was cancelled; it may have run.
    TimedOut,
    /// The driver returned a length other than the one asked for.
    Length,
}

/// A transport failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Io(Fault),
    /// The driver answered with data this contract cannot hold.
    InvalidData,
    /// A record outside the purpose's fixed set (managed
    /// `InvalidDataException` before submission).
    NotAdmitted,
}

impl From<Fault> for Error {
    fn from(fault: Fault) -> Self {
        Self::Io(fault)
    }
}

/// A submission check, evaluated after admission and immediately before
/// submission.
pub type Check<'a> = &'a mut dyn FnMut() -> bool;

/// The device file (managed `RazerSnapTapNativeIo.Request` and `Dispose`).
pub trait Io {
    /// One overlapped request. A read-only request uses the admitted file
    /// object as it is and answers none when it times out; a mutation first
    /// repeats the exact-device admission. `can_submit` is evaluated just
    /// before submission and refuses with `Fault::Deferred`. A successful
    /// request answers exactly `output` bytes.
    fn request(
        &mut self,
        code: u32,
        input: &[u8],
        output: usize,
        timeout_ms: u32,
        read_only: bool,
        can_submit: Option<Check<'_>>,
    ) -> Result<Option<Vec<u8>>, Fault>;

    /// Closes the file, which removes only its own subscription.
    fn close(&mut self) -> Result<(), Fault>;
}

/// The checks a transport's mutations pass: `enable` and `output` refuse
/// when absent, as managed `canEnable ?? false`; `set_hook` admits when
/// absent.
#[derive(Default)]
pub struct Checks {
    pub enable: Option<Box<dyn FnMut() -> bool + Send>>,
    pub output: Option<Box<dyn FnMut() -> bool + Send>>,
    pub set_hook: Option<Box<dyn FnMut() -> bool + Send>>,
}

pub struct Transport<I> {
    io: I,
    purpose: Purpose,
    checks: Checks,
}

const MUTATION_TIMEOUT_MS: u32 = 250;
const READ_TIMEOUT_MS: u32 = 10;

impl<I: Io> Transport<I> {
    pub fn new(io: I, purpose: Purpose, checks: Checks) -> Self {
        Self {
            io,
            purpose,
            checks,
        }
    }

    pub fn purpose(&self) -> Purpose {
        self.purpose
    }

    #[cfg(test)]
    pub(super) fn io(&self) -> &I {
        &self.io
    }

    /// Managed `ReadHooks`: indexes from zero until RzCommon's terminal
    /// error. Any other error, a timeout or a partial record fails the read,
    /// as does a table longer than the enumeration bound.
    pub fn read_hooks(&mut self) -> Result<Vec<HookRecord>, Error> {
        let mut hooks = Vec::new();
        for index in 0..MAXIMUM_HOOKS as u32 {
            let record = match self.io.request(
                protocol::ENUM_INPUT_HOOK,
                &protocol::encode_hook_index(index),
                HOOK_RECORD_LENGTH,
                MUTATION_TIMEOUT_MS,
                true,
                None,
            ) {
                Err(Fault::Win32(ENUM_TERMINAL_ERROR)) => return Ok(hooks),
                result => result?,
            };
            let record = record
                .and_then(|record| HookRecord::try_from(record.as_slice()).ok())
                .ok_or(Error::InvalidData)?;
            hooks.push(record);
        }
        Err(Error::InvalidData)
    }

    /// Managed `SetHook`: only the purpose's own record. A stop refuses the
    /// next hook before submission, after its admission check.
    pub fn set_hook(&mut self, record: &HookRecord) -> Result<(), Error> {
        let check = self
            .checks
            .set_hook
            .as_deref_mut()
            .map(|check| check as Check<'_>);
        set_hook(&mut self.io, self.purpose, record, check)
    }

    /// `set_hook` with this request's own check in place of the stored one,
    /// for a caller whose check reads state it cannot share with the
    /// transport.
    pub fn set_hook_checked(
        &mut self,
        record: &HookRecord,
        check: Option<Check<'_>>,
    ) -> Result<(), Error> {
        set_hook(&mut self.io, self.purpose, record, check)
    }

    /// Managed `ClearHook`: only a fixed clear record of the purpose.
    pub fn clear_hook(&mut self, record: &[u8; CLEAR_HOOK_LENGTH]) -> Result<(), Error> {
        let fixed =
            self.purpose.scan_codes().iter().any(|&scan| {
                protocol::encode_clear_hook(scan, self.purpose).as_ref() == Some(record)
            });
        if !fixed {
            return Err(Error::NotAdmitted);
        }
        mutate(&mut self.io, protocol::CLEAR_INPUT_HOOK, record, None)
    }

    /// Managed `SetHookEnabled(true)`. There is no disable.
    pub fn enable(&mut self) -> Result<(), Error> {
        let mut never = || false;
        let check: Check<'_> = match self.checks.enable.as_deref_mut() {
            Some(check) => check,
            None => &mut never,
        };
        enable(&mut self.io, check)
    }

    /// `enable` with this request's own check in place of the stored one.
    pub fn enable_checked(&mut self, check: Check<'_>) -> Result<(), Error> {
        enable(&mut self.io, check)
    }

    /// Managed `CloseSubscription`.
    pub fn close_subscription(&mut self) -> Result<(), Error> {
        Ok(self.io.close()?)
    }

    /// Managed `TryRead`: one notification within 10 ms. Another kind
    /// answers none; a notification this subscription cannot have asked for
    /// fails.
    pub fn try_read(&mut self) -> Result<Option<Stroke>, Error> {
        let Some(packet) = self.io.request(
            protocol::NOTIFICATION,
            &[],
            NOTIFICATION_LENGTH,
            READ_TIMEOUT_MS,
            true,
            None,
        )?
        else {
            return Ok(None);
        };
        match protocol::decode_input(&packet, self.purpose) {
            Input::Decoded(stroke) => Ok(Some(stroke)),
            Input::Ignored => Ok(None),
            Input::Malformed => Err(Error::InvalidData),
        }
    }

    /// Managed `Send`: `can_submit` replaces the transport's output check
    /// for this request; without either, nothing is sent.
    pub fn send(&mut self, stroke: Stroke, can_submit: Option<Check<'_>>) -> Result<(), Error> {
        let record = protocol::encode_output(stroke, self.purpose).ok_or(Error::NotAdmitted)?;
        let mut never = || false;
        let check: Check<'_> = match (can_submit, self.checks.output.as_deref_mut()) {
            (Some(check), _) => check,
            (None, Some(check)) => check,
            (None, None) => &mut never,
        };
        mutate(&mut self.io, protocol::SEND_INPUT, &record, Some(check))
    }
}

/// Managed `SetHook`'s record check: only the purpose's own record.
fn set_hook<I: Io>(
    io: &mut I,
    purpose: Purpose,
    record: &HookRecord,
    check: Option<Check<'_>>,
) -> Result<(), Error> {
    if !protocol::decode_hook(record).is_some_and(|hook| hook.is_owned(purpose)) {
        return Err(Error::NotAdmitted);
    }
    mutate(io, protocol::SET_INPUT_HOOK, record, check)
}

fn enable<I: Io>(io: &mut I, check: Check<'_>) -> Result<(), Error> {
    mutate(
        io,
        protocol::ENABLE_INPUT_HOOK,
        &protocol::encode_hook_enabled(),
        Some(check),
    )
}

fn mutate<I: Io>(
    io: &mut I,
    code: u32,
    input: &[u8],
    check: Option<Check<'_>>,
) -> Result<(), Error> {
    io.request(code, input, 0, MUTATION_TIMEOUT_MS, false, check)?;
    Ok(())
}
