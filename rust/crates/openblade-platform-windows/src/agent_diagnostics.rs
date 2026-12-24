//! Best-effort current-user diagnostics for the selected native Session Agent.
//! Fixed events contain no peer identity, report data, paths or free-form text.
#![allow(unsafe_code)]
use crate::battery_report::{Failure, custody};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Seek, SeekFrom, Write},
    os::windows::{
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::null_mut,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::{
    Wdk::Storage::FileSystem::{FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN_IF},
    Win32::{
        Security::{
            GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation, TokenSessionId,
        },
        Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_READ,
            FILE_SHARE_WRITE, FILE_WRITE_DATA,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

/// The four pipes that one Session Agent holds per sign-in.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum SessionPipe {
    Display,
    Gpu,
    Audio,
    Battery,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Event {
    BatteryCleanup,
    BatteryRetirement(Failure),
    Origin(io::ErrorKind, Option<i32>),
    Listener(io::ErrorKind, Option<i32>),
    AgentFailure(io::ErrorKind, Option<i32>),
    /// This part of the sign-in lease is already held, with the OS error that
    /// said so. Not a failure: the Agent exits 0 quietly, as managed does,
    /// leaving this line.
    PipeAlreadyOwned(SessionPipe, i32),
    StopEndpointAlreadyOwned(i32),
    FunctionRow(FunctionRowNotice),
    /// Windows power-mode automation could not apply an association, as
    /// managed traces a failed `WindowsPowerModeAutomationResult`.
    WindowsPowerMode(PowerModeNotice),
    /// One session power transition report ended, as the managed relay traces
    /// each result.
    SessionPowerRelay(SessionPowerRelayNotice),
    /// One lighting suppression step failed, as the managed idle policy loop
    /// reports its failures.
    LightingSuppression(LightingSuppressionNotice),
    /// One lighting input step failed, as the managed mute, ambient and audio
    /// meter loops report their failures.
    LightingInput(LightingInputNotice),
    /// One key-triggered lighting step failed, as the managed reactive loop
    /// reports its failures.
    LightingReactive(LightingReactiveNotice),
    /// What the Windows Dynamic Lighting observation saw, or how it failed, as
    /// the managed LampArray observation loop traces both.
    DynamicLighting(DynamicLightingNotice),
    /// One special-key step failed, as the managed special-key pump reports
    /// its failures.
    SpecialKeys(SpecialKeysNotice),
    /// The Fn observer that the function row and the special keys share could
    /// not read the keyboard's Fn reports.
    FunctionKey(FunctionKeyNotice),
    /// One performance-shortcut step failed, as managed's shortcut
    /// composition reports its failures to the loop's error handler.
    PerformanceShortcut(PerformanceShortcutNotice),
}

/// How a performance-shortcut step failed. Error kinds, Win32 codes and
/// `ControlOperationStatus` values only: no notice carries a Service message.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum PerformanceShortcutNotice {
    /// The Raw Input sink that reads the shortcuts could not start; Win32 code.
    InputFailed(u32),
    /// The Raw Input sink ended before it was stopped.
    InputEnded,
    /// A press could not be queued because the role is stopping.
    QueueRejected,
    /// The shortcut ended without its mode applied or confirmed.
    Failed(ShortcutFailure),
    /// The read-only refresh after an unconfirmed reply did not complete.
    RefreshFailed(io::ErrorKind),
    /// A preview request did not complete.
    PreviewFailed(io::ErrorKind),
    /// The Service answered a preview with this `ControlOperationStatus`.
    PreviewRefused(u8),
    /// The preview queue was full, so a press's preview was skipped.
    PreviewOverflowed,
    /// The Tray notification message could not be registered; Win32 code.
    NotificationUnavailable(u32),
    /// A Tray notification could not be posted; Win32 code.
    NotificationNotDelivered(u32),
}

/// Why a performance shortcut failed.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum ShortcutFailure {
    /// The selected mode could not be staged from the latest status.
    NotStaged,
    /// The request did not complete, or its reply was uncertain.
    RequestFailed(io::ErrorKind),
    /// The Service refused the request.
    Refused,
    /// The Service answered with `Failed`.
    NotApplied,
}

/// The failed step of one Windows power-mode apply. Win32 codes only.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum PowerModeNotice {
    ReadFailed(u32),
    SetFailed(u32),
    ConfirmFailed(u32),
    /// Windows confirmed a different configured mode than the one set.
    NotRetained,
    /// The user-configured power mode functions could not be resolved.
    ApiUnavailable,
}

/// How one session power transition report ended. The sequence is the
/// relay's own counter; nothing names the Service, a path or a timing.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum SessionPowerRelayNotice {
    /// The Service answered with this `ControlOperationStatus`, or refused the
    /// request (`None`).
    Answered {
        sequence: i64,
        suspending: bool,
        status: Option<u8>,
    },
    /// The callback budget ran out, or a newer transition superseded this one,
    /// before or during its report.
    Abandoned { sequence: i64, suspending: bool },
    /// The exchange failed.
    Failed {
        sequence: i64,
        suspending: bool,
        kind: io::ErrorKind,
    },
    /// Windows refused the suspend/resume registration; the relay is off.
    RegistrationFailed(u32),
    /// Windows refused to unregister; the callback context is kept alive.
    UnregistrationFailed(u32),
}

/// How a lighting suppression step failed. Win32 codes and error kinds only.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum LightingSuppressionNotice {
    /// A suppression request did not complete: the exchange or its Service
    /// verification failed.
    RequestFailed(io::ErrorKind),
    /// The Service answered a request with this `ControlOperationStatus`
    /// other than Stored or Applied.
    NotAccepted(u8),
    /// The user's idle time could not be read, with the Win32 error.
    IdleUnavailable(Option<i32>),
    /// Windows refused the session display notification, or it cannot be
    /// resolved; the role retries it.
    DisplayRegistrationFailed(u32),
    /// Windows refused to unregister; the callback context is kept alive.
    DisplayUnregistrationFailed(u32),
}

/// The lighting input role a notice belongs to. The microphone mute indicator
/// shares the playback mute role's notices.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum LightingInputRole {
    PlaybackMute,
    MicrophoneMute,
    AmbientAwareness,
    AudioMeter,
}

/// How a lighting input step failed. Win32 codes, `HRESULT`s and error kinds only.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum LightingInputNotice {
    /// A request did not complete: the exchange or its Service verification failed.
    RequestFailed(LightingInputRole, io::ErrorKind),
    /// The Service answered with this `ControlOperationStatus` where the role
    /// needs Applied (a frame) or Stored or Applied (a mute indicator).
    NotAccepted(LightingInputRole, u8),
    /// The role's source failed: the screen sample or the endpoint peak, with
    /// its Win32 error or `HRESULT`. The role recreates it and tries again.
    SourceFailed(LightingInputRole, u32),
    /// Core Audio refused the role's mute subscription; the role retries it.
    MuteWatchFailed(LightingInputRole, u32),
    /// Binding the role's default endpoints failed; the watch retries it.
    MuteBindFailed(LightingInputRole, u32),
    /// The role's mute watch ended without being stopped; the role starts it again.
    MuteWatchEnded(LightingInputRole),
    /// The Service publishes this frame role's ownership, but the role cannot
    /// render it. Recorded once while the reason lasts.
    FramesIneligible(LightingInputRole, FramesIneligibility),
}

/// One Windows Dynamic Lighting observation. Counts, Win32 codes and error
/// kinds only: no notice names a device or carries a Service message.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum DynamicLightingNotice {
    /// How many exact LampArrays are present. Recorded when it changes.
    Observed { exact: u32 },
    /// The present LampArrays could not be enumerated, with the Win32 error;
    /// `None` when Windows returned something undefined.
    ObservationFailed(Option<i32>),
    /// No exact array was found and Windows did not identify one it has.
    UnidentifiedArray,
    /// The user's Dynamic Lighting setting could not be read, with the Win32
    /// error; `None` when it holds another type.
    SettingUnreadable(Option<i32>),
    /// A report did not complete: the exchange or its Service verification
    /// failed.
    RequestFailed(io::ErrorKind),
    /// The Service answered a report with this `ControlOperationStatus` other
    /// than Stored.
    NotRecorded(u8),
}

/// How a key-triggered lighting step failed. Win32 codes and error kinds only:
/// no notice names a key, a device or a timing.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum LightingReactiveNotice {
    /// The keyboard input sink could not start, with its Win32 error; the role
    /// retries it while the Service publishes key-triggered ownership.
    WatchFailed(u32),
    /// The input sink ended without being stopped; the role starts it again.
    WatchEnded,
    /// A pulse request did not complete: the exchange or its Service
    /// verification failed. The pulses waiting behind it are dropped.
    RequestFailed(io::ErrorKind),
    /// The Service answered a pulse with this `ControlOperationStatus` where
    /// the role needs Applied. The pulses waiting behind it are dropped.
    NotAccepted(u8),
    /// The pulse queue was full, so the oldest pulses were dropped.
    Overflowed,
}

/// How a special-key step failed. Slots, action kinds, Win32 codes and error
/// kinds only: no notice names a key sequence, a typed text, a launch target
/// or a path.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum SpecialKeysNotice {
    /// The per-user binding file could not be read; the last bindings stay.
    /// Recorded once while the failure lasts.
    BindingsUnreadable,
    /// The action bound to this key failed.
    ActionFailed(openblade_domain::special_keys::Slot, ActionFailure),
    /// The press queue was full, so a press was skipped.
    Overflowed,
    /// The Raw Input sink that names a press could not start; Win32 code.
    InputFailed(u32),
    /// The Raw Input sink ended before it was stopped.
    InputEnded,
    /// The low-level hook that swallows Fn+Page Up and Fn+Page Down could not
    /// start; Win32 code.
    HookFailed(u32),
    /// The hook ended before it was stopped.
    HookEnded,
}

/// Why the shared Fn observer reads no Fn report. Fn is unknown meanwhile, so
/// neither role acts on it. Each is recorded once while it repeats.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum FunctionKeyNotice {
    /// Its Raw Input subscription could not start; Win32 code.
    InputFailed(u32),
    /// Its Raw Input subscription ended before it was stopped.
    InputEnded,
}

/// Why a bound action failed.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum ActionFailure {
    /// The action needs a value and has none.
    ValueRequired,
    /// The shortcut or web address the action needs cannot be read as one.
    ValueInvalid,
    /// This session's desktop does not receive the user's input (a lock,
    /// sign-in or elevation screen has it), so nothing was sent or started.
    InputElsewhere,
    /// Windows took none of the key or mouse input; Win32 code.
    InputRefused(u32),
    /// Windows took only this many of the inputs; Win32 code. What it took is
    /// not sent again and a key may still be down.
    InputPartial { inserted: u32, error: u32 },
    /// The default microphone could not be toggled; every endpoint was set
    /// back, best effort.
    Microphone(MicrophoneFailure),
    /// The shell did not open the target; Win32 code.
    LaunchRefused(u32),
    /// The effect's own thread could not start or did not answer.
    EffectLost(io::ErrorKind),
    /// The laptop reports no keyboard lighting effect to change to.
    LightingUnavailable,
    /// The laptop does not report Gaming mode, so there is nothing to toggle.
    GamingModeUnavailable,
    /// A request did not complete: the exchange or its Service verification failed.
    RequestFailed(io::ErrorKind),
    /// The Service answered with this `ControlOperationStatus` where the
    /// action needs Stored or Applied.
    NotAccepted(u8),
}

/// Why the microphone mute key changed nothing.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum MicrophoneFailure {
    /// Windows reports no default microphone.
    Missing,
    /// A Core Audio call failed; `HRESULT`.
    Failed(u32),
    /// An endpoint did not keep the requested state.
    NotRetained,
}

/// Why a frame role cannot render the configuration the Service published.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum FramesIneligibility {
    /// The model takes managed's uniform frame branch, which is not implemented.
    UniformFrames,
    /// The refresh rate, the desired lighting or its parameters are undefined
    /// or malformed.
    Malformed,
}

/// Fixed notices of the function-row role. None carries a key sequence, a
/// timing or a path.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum FunctionRowNotice {
    /// The policy admitted this action, but this build has no route for it,
    /// so nothing was executed. Recorded once per action.
    EffectNotAdmitted(openblade_domain::function_row::Action),
    /// A Razer-driver ownership journal may still own the function row, so
    /// the Windows hook is not installed.
    DriverOwnershipJournalPresent,
    /// The driver ownership journals could not be observed.
    DriverOwnershipUnobservable,
    /// The Agent's Razer-driver owner holds the function row, so the Windows
    /// hook is not installed; with `recovery_required`, its uncertain exit
    /// left the row in recovery until its own retry.
    DriverOwnerHoldsRow { recovery_required: bool },
    /// The per-user preferences could not be read; the last value read stays.
    PreferencesUnreadable,
    /// A hook run ended. After an unclean retirement the role installs again
    /// only once the hook is known to be gone with no key held and Windows
    /// reports every input released; otherwise not in this Agent's lifetime.
    HookRetired {
        clean: bool,
        error: Option<crate::function_row_hook::HookError>,
    },
    /// A display brightness key changed nothing because the Agent's display
    /// brightness write was not serving.
    DisplayBrightnessUnavailable,
    /// A display brightness step was refused before any submission, or may
    /// have been submitted without confirmation.
    DisplayBrightnessNotApplied { possibly_submitted: bool },
    /// Fn+R changed nothing because the Agent's refresh-rate write was not
    /// serving.
    RefreshRateUnavailable,
    /// Fn+R changed nothing: the press was refused before any submission.
    RefreshRateRefused(RefreshRateRefusal),
    /// A refresh-rate change may have been submitted without confirmation.
    RefreshRateUnconfirmed,
    /// Fn+R found its queue full, so the press was dropped.
    RefreshRateQueueFull,
    /// The default Fn layer's Raw Input feed could not start, with the Win32
    /// error: Fn stays unknown, so the layer passes every key for that run.
    LayerInputUnavailable(u32),
    /// The function-row status file the Tray reads could not be written. It is
    /// written again until it succeeds; recorded once per run of failures.
    StatusNotWritten,
    /// The Tray brightness message could not be registered, with the Win32
    /// error; no brightness change is shown.
    BrightnessOsdUnavailable(u32),
    /// The Tray could not be notified of one brightness change, with the
    /// Win32 error.
    BrightnessOsdNotDelivered(u32),
    /// An admitted action did not take effect. Recorded once per run of the
    /// same failure.
    ActionNotApplied {
        action: openblade_domain::function_row::Action,
        reason: NotApplied,
    },
    /// The Razer-driver worker's relay to the Agent.
    DriverRelay(DriverRelayNotice),
}

/// Why a press of Fn+R was refused before any submission.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum RefreshRateRefusal {
    /// The latest status no longer admits the layer's shortcut.
    PressNotAdmitted,
    /// No trusted power context.
    PowerUnconfirmed,
    /// The internal display could not be read.
    DisplayUnread,
    /// An unresolved refresh-rate write pauses every other one, and this
    /// press's read may not resolve it.
    WritesPaused,
    /// The display checkpoint admits no record of the change, because no power
    /// source is known, or could not be saved.
    StepUnrecorded,
    /// The write fence: the topology, Origin, session or power context moved,
    /// or the press was canceled.
    ContextMoved,
    /// The display refused the change before its submission.
    WriteRefused,
}

/// What the Agent's end of the Razer-driver worker's function-row relay
/// reports. None carries a key, a request or a path.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum DriverRelayNotice {
    /// The relay could not serve the helper, with the error kind; a panic
    /// of its thread is `Other`.
    Unavailable(io::ErrorKind),
    /// A client that is not the helper's own worker was turned away.
    PeerRefused,
    /// This outcome left a Service submission in doubt: the relay denies
    /// every later request of this helper generation except the display
    /// brightness release it still owes.
    Latched(RelayOutcome),
    /// A connection ended. With `reset`, its worker still owed a display
    /// brightness release, which the Agent tried to send.
    Ended {
        end: RelayEnd,
        reset: Option<RelayReset>,
    },
    /// The relay ended with no connection open and its last worker's
    /// display brightness release still owed, which the Agent tried to send.
    Settled(RelayReset),
    /// The relay's thread had not settled when its helper was dropped; it
    /// starts no further request.
    Retired,
}

/// Why a relay connection ended.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum RelayEnd {
    Stopped,
    Closed,
    Malformed,
    StaleNonce,
    OutOfSequence,
}

/// What one relayed Service request came to.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum RelayOutcome {
    /// The Service's `ControlOperationStatus`.
    Answered(u8),
    Refused,
    NotSent,
    Uncertain,
    /// The relay did not send it.
    Denied,
}

/// What came of the release the Agent owed for a lost worker.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum RelayReset {
    Released,
    /// Certainly not submitted: still owed, and tried again at the next
    /// settle (managed's lost release).
    Lost(RelayOutcome),
    /// Possibly submitted unconfirmed: never sent again.
    Unconfirmed(RelayOutcome),
    /// The Agent's admission did not take it: still owed.
    NotAdmitted,
}

/// Why a function-row action did not take effect.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum NotApplied {
    /// Windows inserted none of the action's keys, with the Win32 error.
    InputRefused(u32),
    /// Windows inserted only the leading part of the action's keys, with
    /// the Win32 error: a key may have been left down.
    InputPartial { inserted: u32, error: u32 },
    /// The Service request was never written: its connection or
    /// verification failed first.
    RequestNotSent(io::ErrorKind),
    /// The request was written and no verified reply came back, so the
    /// Service may have applied it.
    RequestUncertain(io::ErrorKind),
    /// The Service answered with a refusal instead of a result.
    RequestRefused,
    /// The Service answered with this `ControlOperationStatus`.
    NotAccepted(u8),
}

// Both fixed names match the existing managed diagnostics export glob. Keep
// the preceding 1 MiB segment when the current file fills. With no timestamps
// used for ordering, a clock adjustment cannot reverse rotation.
const FILES: [&str; 2] = [
    "OpenBlade.SessionAgent.Native.log",
    "OpenBlade.SessionAgent.Native.previous.log",
];
const LIMIT: u64 = 1024 * 1024;

/// How the log fares.
#[derive(Clone, Copy, Debug)]
pub enum LogState<'a> {
    Opened,
    /// This process has no log.
    NotOpened(&'a io::Error),
    /// The log did not keep one event.
    NotKept(&'a io::Error),
}

/// Told once whether the log opened, and then of each event it could not keep.
/// It runs under the log's lock, so it must not record an event.
pub type StoreObserver = Box<dyn FnMut(LogState<'_>) + Send>;

/// The open log: its directory handle and who hears whether it works.
struct Sink {
    directory: File,
    observer: StoreObserver,
}

impl Sink {
    fn open(directory: io::Result<File>, mut observer: StoreObserver) -> Option<Self> {
        match directory {
            Ok(directory) => {
                observer(LogState::Opened);
                Some(Self {
                    directory,
                    observer,
                })
            }
            Err(error) => {
                observer(LogState::NotOpened(&error));
                None
            }
        }
    }

    fn store(&mut self, event: Event, limit: u64) -> io::Result<()> {
        let stored = store(&self.directory, event, limit);
        if let Err(error) = &stored {
            (self.observer)(LogState::NotKept(error));
        }
        stored
    }
}

static LOGS: Mutex<Option<Sink>> = Mutex::new(None);

#[must_use]
pub struct Registration {
    _private: (),
}

/// Only the selected installed entry registers a sink. Keep the exact logs
/// directory handle for its lifetime; subsequent opens are relative to it.
pub fn register(observer: StoreObserver) -> Option<Registration> {
    if !ordinary_session() {
        return None;
    }
    let mut logs = LOGS.lock().ok()?;
    if logs.is_some() {
        return None;
    }
    *logs = Sink::open(
        custody::local_data().and_then(|root| open_logs(&root)),
        observer,
    );
    logs.is_some().then_some(Registration { _private: () })
}

impl Drop for Registration {
    fn drop(&mut self) {
        if let Ok(mut logs) = LOGS.lock() {
            logs.take();
        }
    }
}

pub fn record(event: Event) {
    let stored = LOGS
        .lock()
        .ok()
        .and_then(|mut logs| logs.as_mut().map(|sink| sink.store(event, LIMIT)));
    fallback(event, stored, &mut io::stderr());
}

const MAX_FALLBACK_BYTES: usize = 512;

fn fallback(event: Event, stored: Option<io::Result<()>>, stderr: &mut impl Write) {
    if matches!(stored, Some(Ok(()))) {
        return;
    }
    // This fixed representation accepts only enum variants and numbers. The
    // persistence error itself may contain a path and is never formatted.
    let mut buffer = [0u8; MAX_FALLBACK_BYTES];
    let mut line = io::Cursor::new(&mut buffer[..]);
    if writeln!(line, "OpenBlade.SessionAgent.Native {event:?}").is_ok() {
        let count = line.position() as usize;
        let _ = stderr.write_all(&buffer[..count]);
    }
}

/// Whether this process may write the signed-in user's files: not elevated, and
/// not in the services' session.
pub fn ordinary_session() -> bool {
    let mut raw = null_mut();
    // SAFETY: read only the current process token. Windows returns an owned handle.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } == 0 {
        return false;
    }
    let token = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut elevation = TOKEN_ELEVATION::default();
    let mut session = 0u32;
    let mut size = 0;
    // SAFETY: exact output types and sizes for these token information classes.
    unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenElevation,
            (&raw mut elevation).cast(),
            size_of_val(&elevation) as u32,
            &mut size,
        ) != 0
            && elevation.TokenIsElevated == 0
            && GetTokenInformation(
                token.as_raw_handle(),
                TokenSessionId,
                (&raw mut session).cast(),
                size_of_val(&session) as u32,
                &mut size,
            ) != 0
            && session != 0
    }
}

fn open_logs(root: &Path) -> io::Result<File> {
    let mut held = custody::pin_directories(root)?;
    for dir in ["OpenBlade", "Logs"] {
        let child = custody::relative(
            held.last().expect("local root pinned"),
            OsStr::new(dir),
            FILE_READ_DATA | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_OPEN_IF,
            FILE_DIRECTORY_FILE,
            None,
        )?;
        let meta = child.metadata()?;
        if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::other("invalid diagnostic directory"));
        }
        held.push(child);
    }
    Ok(held.pop().expect("logs directory pinned"))
}

fn store(parent: &File, event: Event, limit: u64) -> io::Result<()> {
    let sd = custody::private_descriptor()?;
    let open = |name: &str| -> io::Result<File> {
        let file = custody::relative(
            parent,
            OsStr::new(name),
            FILE_READ_ATTRIBUTES | FILE_READ_DATA | FILE_WRITE_DATA,
            FILE_SHARE_READ,
            FILE_OPEN_IF,
            FILE_NON_DIRECTORY_FILE,
            Some(&sd),
        )?;
        custody::plain_identity(&file)?;
        Ok(file)
    };

    // The primary file is always opened first, excluding concurrent writers
    // across processes. Only these fixed, verified single-link files can change.
    let mut current = open(FILES[0])?;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let line = format!("{timestamp} OpenBlade.SessionAgent.Native {event:?}\n");
    if line.len() as u64 > limit {
        return Err(io::Error::other("diagnostic record exceeds limit"));
    }
    let size = current.metadata()?.len();
    if size.saturating_add(line.len() as u64) > limit {
        let mut previous = open(FILES[1])?;
        previous.set_len(0)?;
        if size <= limit {
            let copied =
                std::io::copy(&mut std::io::Read::take(&mut current, size), &mut previous)?;
            if copied != size {
                return Err(io::Error::other("incomplete diagnostic rotation"));
            }
            previous.flush()?;
        }
        current.set_len(0)?;
    }
    current.seek(SeekFrom::End(0))?;
    current.write_all(line.as_bytes())?;
    current.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, sync::Arc};
    use windows_sys::{Win32::System::Com::CoCreateGuid, core::GUID};

    #[test]
    fn fallback_delivers_only_the_typed_event_when_persistence_is_unavailable() {
        let event = Event::BatteryRetirement(Failure::StopUnconfirmed);
        let mut bytes = Vec::new();
        fallback(event, Some(Ok(())), &mut bytes);
        assert!(bytes.is_empty());

        for outcome in [
            None,
            Some(Err(io::Error::other(r"C:\sensitive\report.xml"))),
        ] {
            bytes.clear();
            fallback(event, outcome, &mut bytes);
            assert_eq!(
                bytes,
                b"OpenBlade.SessionAgent.Native BatteryRetirement(StopUnconfirmed)\n"
            );
            assert!(bytes.len() <= MAX_FALLBACK_BYTES);
        }
        // A fixed-capacity writer with no space reports WriteZero. Failure of
        // the last sink is best-effort and cannot replace the product outcome.
        fallback(event, None, &mut &mut [][..]);
    }
    #[test]
    fn an_already_owned_note_is_a_fixed_non_failure_line_with_the_os_error() {
        for (event, expected) in [
            (
                Event::PipeAlreadyOwned(SessionPipe::Display, 5),
                &b"OpenBlade.SessionAgent.Native PipeAlreadyOwned(Display, 5)
"[..],
            ),
            (
                Event::StopEndpointAlreadyOwned(183),
                &b"OpenBlade.SessionAgent.Native StopEndpointAlreadyOwned(183)
"[..],
            ),
        ] {
            let mut bytes = Vec::new();
            fallback(event, None, &mut bytes);
            assert_eq!(bytes, expected);
            // The terminal failure record is a different event.
            assert!(!matches!(event, Event::AgentFailure(..)));
        }
    }

    #[test]
    fn typed_native_events_are_exportable_bounded_and_reject_foreign_hardlinks() {
        let mut id = GUID::default();
        assert!(unsafe { CoCreateGuid(&mut id) } >= 0);
        let root = custody::long_temp_dir().join(format!(
            "OpenBlade.AgentDiagnostics.{:08x}{:04x}{:04x}{:016x}",
            id.data1,
            id.data2,
            id.data3,
            u64::from_be_bytes(id.data4)
        ));
        fs::create_dir(&root).unwrap();
        let dir = root.join("OpenBlade").join("Logs");
        let current = dir.join(FILES[0]);
        let previous = dir.join(FILES[1]);
        let limit = 220;
        let heard = Arc::new(Mutex::new(Vec::new()));
        let observer = || -> StoreObserver {
            let heard = Arc::clone(&heard);
            Box::new(move |state| {
                heard.lock().unwrap().push(match state {
                    LogState::Opened => "opened",
                    LogState::NotOpened(_) => "not opened",
                    LogState::NotKept(_) => "not kept",
                });
            })
        };
        // A file where the folder belongs.
        fs::write(root.join("OpenBlade"), b"").unwrap();
        assert!(Sink::open(open_logs(&root), observer()).is_none());
        assert_eq!(*heard.lock().unwrap(), ["not opened"]);
        fs::remove_file(root.join("OpenBlade")).unwrap();
        heard.lock().unwrap().clear();
        let mut sink = Sink::open(open_logs(&root), observer()).unwrap();
        for _ in 0..8 {
            sink.store(Event::BatteryCleanup, limit).unwrap();
        }
        sink.store(
            Event::AgentFailure(io::ErrorKind::PermissionDenied, Some(5)),
            limit,
        )
        .unwrap();
        assert_eq!(*heard.lock().unwrap(), ["opened"], "and nothing else");
        for path in [&current, &previous] {
            assert!((1..=limit).contains(&fs::metadata(path).unwrap().len()));
        }
        assert!(
            fs::read_to_string(&current)
                .unwrap()
                .contains("AgentFailure(PermissionDenied, Some(5))")
        );
        assert!(
            fs::read_to_string(&previous)
                .unwrap()
                .contains("BatteryCleanup")
        );
        fs::remove_file(&current).unwrap();
        let other = root.join("untouched");
        fs::write(&other, b"original").unwrap();
        fs::hard_link(&other, &current).unwrap();
        assert!(sink.store(Event::BatteryCleanup, limit).is_err());
        assert_eq!(*heard.lock().unwrap(), ["opened", "not kept"]);
        assert_eq!(fs::read(&other).unwrap(), b"original");
        fs::remove_file(&current).unwrap();
        fs::remove_file(&other).unwrap();
        fs::remove_file(&previous).unwrap();
        drop(sink);
        fs::remove_dir(&dir).unwrap();
        fs::remove_dir(dir.parent().unwrap()).unwrap();
        fs::remove_dir(&root).unwrap();
    }
}
