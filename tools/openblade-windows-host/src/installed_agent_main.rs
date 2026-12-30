//! Standalone installed sign-in entry. Fixture modules are outside this binary.
//!
//! The installed Agent has no console, as the managed Agent is a WinExe: a
//! sign-in task, Windows Error Reporting restart or Restart Manager launch must
//! not open a console window. Nothing here depends on one. Standard handles are
//! absent, and Rust's stderr and stdout then drop writes instead of failing.
#![cfg_attr(not(test), windows_subsystem = "windows")]

#[cfg(windows)]
#[allow(dead_code)] // Shared with the Service entry, which owns the lifetime ingress.
pub(crate) mod origin_lifetime;

include!(concat!(env!("OUT_DIR"), "/agent_identity.rs"));

// THX audio binds its packages through it, and so does the Razer-driver
// SnapTap supplier, which has no caller yet.
#[cfg(all(windows, feature = "driver-api-trust"))]
#[allow(dead_code)] // Shared with the Service's driver API backends.
mod driver_trust;
#[cfg(windows)]
#[allow(dead_code)] // Shared with the Service entry, which deletes records.
mod held_file;
#[cfg(windows)]
mod loaded_origin;
#[cfg(windows)]
mod native_package;
#[cfg(windows)]
mod pipe_server_identity;
#[cfg(windows)]
mod retained_process;
#[cfg(windows)]
#[allow(dead_code)] // Shared with the Service entry, which checks its SCM identity.
#[path = "windows/scm/identity.rs"]
mod scm_identity;
#[cfg(windows)]
#[allow(dead_code)] // Shared with the Service entry, which folds records.
mod sealed_files;
#[cfg(windows)]
mod service_frame;
#[cfg(windows)]
#[allow(dead_code)] // Shared with the Service entry, which resolves its install location.
mod service_install_identity;
#[cfg(windows)]
#[allow(dead_code)] // Also contains producer helpers when both candidates are enabled.
mod service_status;
#[cfg(windows)]
mod session_native;
#[cfg(windows)]
#[allow(dead_code)] // Shared with the Service entry and the development writer.
mod windows_protected_path;
#[cfg(windows)]
mod windows_token;

#[cfg(not(test))]
fn main() -> std::process::ExitCode {
    std::hint::black_box(&NATIVE_ARTIFACT_IDENTITY);
    // A THX helper of this image serves its parent and never acquires the
    // Agent origin: only the exact helper arguments select it.
    #[cfg(all(windows, feature = "agent-thx-audio-v1"))]
    {
        let arguments: Vec<std::ffi::OsString> = std::env::args_os().collect();
        if let Some((pipe, parent)) = session_native::thx_audio::helper::arguments(&arguments) {
            return std::process::ExitCode::from(
                session_native::thx_audio::helper::windows::entry(&pipe, parent),
            );
        }
    }
    // A Razer-driver helper or worker of this image serves its owner and
    // never acquires the Agent origin: only the exact mode arguments select
    // it.
    #[cfg(all(windows, feature = "agent-snap-tap-driver-v1"))]
    {
        let arguments: Vec<std::ffi::OsString> = std::env::args_os().collect();
        if session_native::keyboard_driver_host::requested(&arguments) {
            let code = session_native::keyboard_driver_host::entry(&arguments);
            return std::process::ExitCode::from(u8::try_from(code).unwrap_or(1));
        }
    }
    #[cfg(all(windows, openblade_agent_endpoint))]
    let _diagnostics = {
        session_native::crash_report::install();
        session_native::log_health::register()
    };
    #[cfg(windows)]
    {
        use session_native::exit::{Failure, conclude, guarded, raise_fail_fast};
        // Everything the entry owns, Origin included, is released when it
        // returns; only then is the failure reported and, for a fault or a
        // panic, raised so Windows Error Reporting sees a crash.
        let outcome = guarded(|| {
            let origin = loaded_origin::Origin::acquire("agent", &NATIVE_ARTIFACT_IDENTITY)
                .map_err(|error| Failure::Denied(session_native::origin_error(error)))?;
            session_native::entry_installed(origin)
        });
        conclude(
            outcome,
            |error| {
                #[cfg(not(openblade_agent_endpoint))]
                {
                    use std::io::Write;
                    // Best effort: a GUI-subsystem process may have no stderr.
                    let _ = writeln!(
                        std::io::stderr(),
                        "OpenBlade installed Session Agent candidate: {error}"
                    );
                }
                #[cfg(openblade_agent_endpoint)]
                session_native::diagnostics::terminal(
                    error,
                    openblade_platform_windows::agent_diagnostics::record,
                );
            },
            |owned| {
                // Managed traces this and exits 0. One non-terminal line, never a
                // failure record, so a genuine claim failure stays visible.
                #[cfg(openblade_agent_endpoint)]
                openblade_platform_windows::agent_diagnostics::record(match owned {
                    session_native::exit::Owned::Pipe(pipe, code) => {
                        openblade_platform_windows::agent_diagnostics::Event::PipeAlreadyOwned(
                            pipe, code,
                        )
                    }
                    session_native::exit::Owned::StopEndpoint(code) => {
                        openblade_platform_windows::agent_diagnostics::Event::StopEndpointAlreadyOwned(
                            code,
                        )
                    }
                });
                #[cfg(not(openblade_agent_endpoint))]
                {
                    use std::io::Write;
                    let _ = writeln!(
                        std::io::stderr(),
                        "OpenBlade installed Session Agent candidate: {owned:?}"
                    );
                }
            },
            raise_fail_fast,
        )
    }
    #[cfg(not(windows))]
    {
        eprintln!(
            "OpenBlade installed Session Agent candidate: {}",
            std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "the installed Session Agent candidate requires Windows",
            )
        );
        std::process::ExitCode::FAILURE
    }
}
