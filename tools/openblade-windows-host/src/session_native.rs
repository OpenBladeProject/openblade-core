use std::io;

#[cfg(any(
    feature = "agent-function-row-v1",
    feature = "agent-snap-tap-windows-v1"
))]
// The journal and marker readers treat only a missing file as unrecorded.
mod absence;
#[cfg(feature = "agent-application-reporter-v1")]
#[cfg_attr(test, allow(dead_code, unused_imports))]
// The production transport is built only by the non-test installed monitor.
mod application;
#[cfg(feature = "agent-battery-report-v1")]
#[cfg_attr(test, allow(dead_code))]
// The production supplier is built only by the non-test installed monitor.
mod battery;
#[cfg(openblade_agent_endpoint)]
#[cfg_attr(test, allow(dead_code))]
// Only the non-test installed entry installs the hook for the user's folder.
pub(crate) mod crash_report;
#[cfg(openblade_agent_endpoint)]
pub(crate) mod diagnostics;
#[cfg(feature = "agent-display-query-v1")]
#[cfg_attr(test, allow(dead_code))]
// The production suppliers are built only by the non-test installed monitor.
mod display_query;
#[cfg(any(
    feature = "agent-function-row-v1",
    feature = "agent-snap-tap-windows-v1"
))]
// The Windows-hook roles refuse while a Razer-driver journal may own their keys.
mod driver_journal;
pub(crate) mod exit;
#[cfg(openblade_agent_endpoint)]
mod feature_lifetime;
#[cfg(openblade_agent_function_key)]
#[cfg_attr(test, allow(dead_code))]
// The production subscription is built only by the non-test installed monitor.
mod function_key;
#[cfg(feature = "agent-function-row-v1")]
#[cfg_attr(test, allow(dead_code))]
// The production hooks are built only by the non-test installed monitor.
mod function_row;
#[cfg(feature = "agent-gpu-v1")]
mod gpu;
#[cfg(any(
    feature = "agent-function-row-v1",
    feature = "agent-snap-tap-windows-v1"
))]
// The SnapTap coordinators publish their transfer flags; the function row and
// the other coordinator read them.
mod input_owner;
#[cfg(any(
    feature = "agent-function-row-v1",
    feature = "agent-snap-tap-windows-v1"
))]
#[cfg_attr(any(test, not(feature = "agent-snap-tap-driver-v1")), allow(dead_code))]
// The function row settles what an ended run left only over released inputs,
// as the Razer-driver backend starts and rearms.
mod input_release;
#[cfg(not(test))]
mod installed_monitor;
#[cfg(feature = "agent-snap-tap-windows-v1")]
#[cfg_attr(not(any(test, feature = "agent-snap-tap-driver-v1")), allow(dead_code))]
// Without its own feature the Razer-driver backend has no role caller. Tests
// build none of its roles, so an item only the roles use allows itself.
mod keyboard_driver;
#[cfg(any(
    feature = "agent-function-row-v1",
    feature = "agent-snap-tap-windows-v1"
))]
#[cfg_attr(not(feature = "agent-snap-tap-windows-v1"), allow(dead_code))]
// The status files the function row and SnapTap leave for the Tray.
mod keyboard_status;
// The helper and worker modes this image runs as, selected before the Agent
// origin is acquired.
#[cfg(all(feature = "agent-snap-tap-driver-v1", not(test)))]
pub(crate) use keyboard_driver::host as keyboard_driver_host;
#[cfg(openblade_agent_lighting)]
#[cfg_attr(test, allow(dead_code))]
// The production sources are built only by the non-test installed monitor.
mod lighting;
#[cfg(feature = "agent-snap-tap-driver-v1")]
#[cfg_attr(test, allow(dead_code))]
// The Razer-driver helper judges the process an ownership record names.
mod live_process;
#[cfg(openblade_agent_endpoint)]
#[cfg_attr(test, allow(dead_code))]
// Only the non-test installed entry registers the log.
pub(crate) mod log_health;
#[cfg(feature = "agent-performance-shortcut-v1")]
#[cfg_attr(test, allow(dead_code, unused_imports))]
// The production role is built only by the non-test installed monitor.
mod performance_shortcut;
#[cfg(openblade_display_write)]
mod power_admission;
#[cfg(feature = "agent-power-mode-automation-v1")]
#[cfg_attr(test, allow(dead_code))]
// The production supplier is built only by the non-test installed monitor.
mod power_mode;
#[cfg(feature = "agent-session-power-relay-v1")]
#[cfg_attr(test, allow(dead_code))]
// The production registration is built only by the non-test installed monitor.
mod power_relay;
#[cfg(any(
    feature = "agent-power-mode-automation-v1",
    feature = "agent-session-power-relay-v1",
    feature = "agent-lighting-policy-v1",
    feature = "agent-snap-tap-driver-v1"
))]
#[cfg_attr(test, allow(dead_code))]
// Only the production supplier and registrations load it.
mod powrprof;
#[cfg_attr(test, allow(dead_code))]
// Only the non-test installed entry registers a restart.
mod restart;
#[allow(dead_code)]
mod scm_peer;
pub(crate) mod service_client;
#[cfg(any(
    feature = "agent-lighting-policy-v1",
    feature = "agent-snap-tap-driver-v1"
))]
#[cfg_attr(any(test, not(feature = "agent-snap-tap-driver-v1")), allow(dead_code))]
// The lighting suppression role holds a registration of its own; the
// Razer-driver supervisor and worker read the latest state.
mod session_display;
// The names one Agent holds per sign-in, taken before any role starts.
mod sign_in_lease;
#[cfg(feature = "agent-snap-tap-windows-v1")]
#[cfg_attr(test, allow(dead_code))]
// The production role is built only by the non-test installed monitor.
mod snap_tap;
#[cfg(feature = "agent-special-keys-v1")]
#[cfg_attr(test, allow(dead_code, unused_imports))]
// The production transport is built only by the non-test installed monitor.
mod special_keys;
#[cfg(feature = "agent-thx-audio-v1")]
#[cfg_attr(test, allow(dead_code))]
// The production endpoint and helper are built only by the non-test entry.
pub(crate) mod thx_audio;
#[cfg(openblade_agent_endpoint)]
// The ownership journals' boot identity and times, and the times of the status
// files, the log's own record and the crash files.
#[cfg_attr(not(feature = "agent-snap-tap-windows-v1"), allow(dead_code))]
mod time;
mod token;
#[cfg(any(
    feature = "agent-application-reporter-v1",
    feature = "agent-session-power-relay-v1",
    openblade_agent_lighting
))]
#[cfg_attr(test, allow(dead_code))]
// The roles host their transports only in the non-test installed monitor.
mod transport_thread;
#[cfg(any(
    feature = "agent-function-row-v1",
    feature = "agent-special-keys-v1",
    feature = "agent-snap-tap-windows-v1",
    feature = "agent-thx-audio-v1"
))]
// The preference readers of the THX integration, the function row, the
// special keys and SnapTap bind preferences.json through one shared read.
mod ui_preferences;
#[cfg(openblade_agent_endpoint)]
#[cfg_attr(
    any(
        test,
        not(any(openblade_display_write, feature = "agent-function-row-v1"))
    ),
    allow(dead_code)
)]
// The log's record, the crash files, the special keys, SnapTap and THX audio
// read only the known folder; the session queries serve the display writes and
// the function row.
// Only the non-test installed monitor resolves the user environment.
mod user_environment;

// Preserve the source of installed-origin failures across the monitor and
// Service-authority wrappers. Default/unselected entry error behavior is unchanged.
fn verify_origin(origin: &crate::loaded_origin::Origin) -> io::Result<()> {
    origin.verify().map_err(origin_error)
}

pub(crate) fn origin_error(error: io::Error) -> io::Error {
    #[cfg(openblade_agent_endpoint)]
    let error = diagnostics::origin(error);
    error
}

fn listener_error(error: io::Error) -> io::Error {
    #[cfg(openblade_agent_endpoint)]
    let error = diagnostics::listener(error);
    error
}

/// The Agent runs as the signed-in user, never elevated or as a service, in the
/// session its Origin was acquired in.
#[cfg_attr(test, allow(dead_code))]
fn admit_token(token: &token::ProcessTokenEvidence, origin_session: u32) -> io::Result<()> {
    if !token.primary
        || token.elevated
        || token.token_session == 0
        || token.token_session != token.process_session
        || token.process_session != origin_session
        || matches!(token.sid.as_str(), "S-1-5-18" | "S-1-5-19" | "S-1-5-20")
    {
        return Err(denied("unexpected native Agent process token"));
    }
    Ok(())
}

/// Bind the launch to the installed image directory. Setup's sign-in action
/// starts the Agent there, but Windows Application Restart cannot set a working
/// directory, so a restarted Agent starts elsewhere. The directory is therefore
/// not an admission rule: Origin has already proved the image, package, process
/// and session, and nothing before this point resolves a relative path (every
/// store is an absolute known-folder path, and `SetDefaultDllDirectories` in
/// `Origin::acquire` already removed the working directory from DLL search).
/// What is left is to make the directory what the sign-in action would have made
/// it, so later code that resolves a path against it sees the install directory
/// and never a user-writable one.
#[cfg_attr(test, allow(dead_code))]
fn bind_working_directory(
    current: io::Result<std::path::PathBuf>,
    image_parent: Option<&std::path::Path>,
    set: impl FnOnce(&std::path::Path) -> io::Result<()>,
) -> io::Result<()> {
    let parent = image_parent.ok_or_else(|| denied("agent image parent missing"))?;
    if current.is_ok_and(|current| current == parent) {
        return Ok(());
    }
    set(parent).map_err(|_| denied("native Agent working directory could not be bound"))
}

/// Nothing that acts for the user starts before the whole lease is held, and
/// Windows is asked to restart only an Agent that holds it. Managed registers
/// the same restart, best effort, once it owns its pipes.
fn become_the_agent<L, A: restart::Api>(
    lease: impl FnOnce() -> Result<L, exit::Failure>,
    api: A,
) -> Result<(L, restart::Registration<A>), exit::Failure> {
    let lease = lease()?;
    let mut restart = restart::Registration::new(api);
    let _ = restart.try_register();
    Ok((lease, restart))
}

#[cfg(not(test))]
pub(crate) fn entry_installed(
    origin: std::sync::Arc<crate::loaded_origin::Origin>,
) -> Result<(), exit::Failure> {
    use exit::Failure::Denied;
    let token = token::process_token_evidence().map_err(Denied)?;
    admit_token(&token, origin.session).map_err(Denied)?;
    bind_working_directory(std::env::current_dir(), origin.image.parent(), |parent| {
        std::env::set_current_dir(parent)
    })
    .map_err(Denied)?;
    let (lease, restart) = become_the_agent(
        || sign_in_lease::SignInLease::current_user(&origin.image),
        restart::Windows,
    )?;
    // This standalone Agent owns process-wide COM security before any selected
    // supplier starts. Cache failures too; only brightness becomes unavailable.
    #[cfg(feature = "agent-display-query-v1")]
    let _com_security = openblade_platform_windows::brightness::initialize_process_security();
    installed_monitor::run(origin, lease, restart)
}

fn denied(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

#[cfg(test)]
mod tests;
