//! One Session Agent per sign-in, managed or native.
//!
//! Managed `Program.RunAsync` keeps the Agent single by owning the user's four
//! session pipes before it builds any role: Display, GPU, audio, then battery.
//! It exits quietly when any of them is held. This Agent takes the same names
//! in the same order, whatever roles its build has, so either Agent refuses to
//! start beside the other. Display decides: both take it first, so of two
//! Agents that start together one gets it and the other holds nothing.
//!
//! The names carry the user and the session. They exclude Agents of different
//! images, which the stop event, named after the image path, does not.
//!
//! See docs/windows-native-agent-sign-in-lease.md.
#![allow(unsafe_code)]

use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    thread,
    time::{Duration, Instant},
};

use openblade_platform_windows::agent_diagnostics::SessionPipe;
use openblade_windows_host::pipe::Endpoint;
use sha2::{Digest, Sha256};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_INVALID_HANDLE, ERROR_PIPE_BUSY,
        GetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    System::Threading::{CreateEventW, WaitForSingleObject},
};

use super::exit::{Failure, Owned};

/// How long the names after Display may stay held once this Agent has Display.
/// No Agent is running then: what still holds one is an Agent whose process is
/// being torn down, or not an Agent.
const SETTLE: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(20);

/// The time the settle runs on, so that a test can follow it exactly.
trait Clock {
    fn now(&self) -> Instant;
    fn sleep(&self, duration: Duration);
}

struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, duration: Duration) {
        thread::sleep(duration);
    }
}

/// The user's session pipes. A role gets its endpoint from the lease, so it
/// can only serve a name that this Agent holds.
pub(super) struct Endpoints {
    pub(super) display: Endpoint,
    pub(super) gpu: Endpoint,
    pub(super) audio: Endpoint,
    pub(super) battery: Endpoint,
}

impl Endpoints {
    #[cfg(not(test))]
    fn current_user() -> io::Result<Self> {
        Ok(Self {
            display: Endpoint::current_user_display()?,
            gpu: Endpoint::current_user_gpu()?,
            audio: Endpoint::current_user_audio()?,
            battery: Endpoint::current_user_battery()?,
        })
    }
}

pub(super) struct SignInLease {
    // Read by the roles that serve a pipe; a build may have none.
    #[allow(dead_code)]
    pub(super) endpoints: Endpoints,
    stop: OwnedHandle,
    _claims: [OwnedHandle; 4],
}

impl SignInLease {
    /// The lease of this sign-in for the Agent of `image`.
    #[cfg(not(test))]
    pub(super) fn current_user(image: &Path) -> Result<&'static Self, Failure> {
        let endpoints = Endpoints::current_user()
            .map_err(|error| Failure::Denied(super::listener_error(error)))?;
        Self::hold(endpoints, &stop_event_name(image), &SystemClock)
    }

    /// Acquires the lease until the process ends. Nothing releases it earlier:
    /// a panic can leave a role's hook or write thread running, and a blocked
    /// one outlives the runtime. Windows frees the names once none can act.
    fn hold(
        endpoints: Endpoints,
        stop_event: &str,
        clock: &impl Clock,
    ) -> Result<&'static Self, Failure> {
        Self::acquire(endpoints, stop_event, clock).map(|lease| &*Box::leak(Box::new(lease)))
    }

    /// Takes every name or none: a refusal releases what it took, Display last.
    fn acquire(
        endpoints: Endpoints,
        stop_event: &str,
        clock: &impl Clock,
    ) -> Result<Self, Failure> {
        // Not awaited, as in managed: an Agent that holds Display is running or
        // still ending.
        let display = claim(SessionPipe::Display, &endpoints.display)?;
        // One deadline for all that follows.
        let settle = Settle {
            clock,
            deadline: clock.now() + SETTLE,
        };
        let gpu = settle.take(|| claim(SessionPipe::Gpu, &endpoints.gpu))?;
        let audio = settle.take(|| claim(SessionPipe::Audio, &endpoints.audio))?;
        let battery = settle.take(|| claim(SessionPipe::Battery, &endpoints.battery))?;
        let stop = settle.take(|| create_stop_event(stop_event))?;
        Ok(Self {
            endpoints,
            stop,
            _claims: [battery, audio, gpu, display],
        })
    }

    /// Whether Setup or the Tray has asked this Agent to stop.
    pub(super) fn stop_requested(&self) -> io::Result<bool> {
        // SAFETY: the lease owns the event handle.
        match unsafe { WaitForSingleObject(self.stop.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

/// The wait for what an ending Agent still holds.
struct Settle<'a, C> {
    clock: &'a C,
    deadline: Instant,
}

impl<C: Clock> Settle<'_, C> {
    /// Repeats a refused `take` until the deadline. Any other failure is final.
    fn take<T>(&self, mut take: impl FnMut() -> Result<T, Failure>) -> Result<T, Failure> {
        loop {
            match take() {
                Err(Failure::Quiet(_)) if self.clock.now() < self.deadline => {
                    self.clock.sleep(POLL);
                }
                result => return result,
            }
        }
    }
}

/// Windows reports a held name alike whoever holds it, so an Agent and a
/// stranger refuse this one the same way.
fn claim(pipe: SessionPipe, endpoint: &Endpoint) -> Result<OwnedHandle, Failure> {
    endpoint
        .claim()
        .map_err(|error| match error.raw_os_error() {
            Some(code)
                if [ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY].contains(&code.cast_unsigned()) =>
            {
                Failure::Quiet(Owned::Pipe(pipe, code))
            }
            _ => Failure::Denied(super::listener_error(error)),
        })
}

/// Creates the event Setup and the Tray stop the Agent with. An event that
/// already exists is never adopted, as managed adopts it: it can be signaled
/// already, and its owner can signal or reset it.
fn create_stop_event(name: &str) -> Result<OwnedHandle, Failure> {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: a NUL-terminated name and default security; the error is read
    // before any other call can change it.
    let (raw, code) = unsafe {
        let raw = CreateEventW(std::ptr::null(), 1, 0, name.as_ptr());
        (raw, GetLastError())
    };
    let held = Failure::Quiet(Owned::StopEndpoint(code.cast_signed()));
    if raw.is_null() {
        // The name belongs to an event this user cannot open, or to an object
        // of another type.
        return Err(match code {
            ERROR_ACCESS_DENIED | ERROR_INVALID_HANDLE => held,
            _ => Failure::Denied(io::Error::from_raw_os_error(code.cast_signed())),
        });
    }
    // SAFETY: a successful CreateEventW returns an owned handle.
    let event = unsafe { OwnedHandle::from_raw_handle(raw) };
    if code == ERROR_ALREADY_EXISTS {
        return Err(held);
    }
    Ok(event)
}

/// Managed `SessionAgentShutdownEndpoint.ForExecutablePath` for a full path.
fn stop_event_name(image: &Path) -> String {
    let upper: String = image.to_string_lossy().chars().map(managed_upper).collect();
    let digest = Sha256::digest(upper.as_bytes());
    let hash: String = digest[..16].iter().map(|b| format!("{b:02X}")).collect();
    format!(r"Local\OpenBlade.SessionAgent.Shutdown.{hash}")
}

/// `ToUpperInvariant` of one character. .NET maps one character to one, so it
/// leaves a letter alone whose uppercase is longer, such as a sharp s, unless
/// Unicode also gives it a single capital: those are the Greek letters with a
/// small iota below. It leaves a dotless i alone too. Rust and the Windows ICU
/// follow their own Unicode versions, so a letter that only the newer one cases
/// can still differ.
fn managed_upper(character: char) -> char {
    let capital = |offset| char::from_u32(character as u32 + offset).unwrap_or(character);
    match character {
        '\u{1F80}'..='\u{1F87}' | '\u{1F90}'..='\u{1F97}' | '\u{1FA0}'..='\u{1FA7}' => capital(8),
        '\u{1FB3}' | '\u{1FC3}' | '\u{1FF3}' => capital(9),
        'ı' => character,
        _ => {
            let mut upper = character.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(single), None) => single,
                _ => character,
            }
        }
    }
}

#[cfg(test)]
mod tests;
