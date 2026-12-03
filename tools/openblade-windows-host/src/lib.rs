//! Development contracts for the Windows host.

pub mod configuration;
pub mod cpu_worker;
pub mod json_object;

#[cfg(windows)]
pub fn valid_dev_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(windows)]
pub mod configuration_writer;

#[cfg(windows)]
pub mod fan_stop_entry;
#[cfg(windows)]
pub mod fan_stop_guardian;

// The guardian owner holds InpOut and the duty session in its own process;
// it must never compile into the Service or the Session Agent.
#[cfg(all(
    feature = "service-fan-stop-guardian-v1",
    any(
        feature = "installed-service-candidate",
        feature = "native-agent-entry-compile-check"
    )
))]
compile_error!(
    "service-fan-stop-guardian-v1 is the guardian process's owner; it never builds into the Service or the Session Agent"
);
#[cfg(all(windows, feature = "service-fan-stop-guardian-host-v1"))]
pub mod fan_stop_host;
// The guardian store: the Service reads its reservation at start, and the
// guardian host keeps its run roots in it.
#[cfg(all(windows, feature = "service-fan-stop-guardian-v1"))]
pub mod fan_stop_owner;
#[cfg(all(
    windows,
    any(
        feature = "service-fan-stop-v1",
        feature = "service-fan-stop-guardian-host-v1"
    )
))]
pub mod fan_stop_store;

#[cfg(windows)]
pub mod pipe;

#[cfg(windows)]
pub mod reporter_pipe;

#[cfg(windows)]
mod windows_protected_path;
#[cfg(windows)]
mod windows_token;

#[cfg(windows)]
#[allow(dead_code)] // The library never retains a monitor; the Session Agent's Service client does.
mod pipe_server_identity;
#[cfg(windows)]
mod retained_process;

#[cfg(windows)]
mod native_package;
#[cfg(windows)]
#[allow(dead_code)]
mod service_install_identity;

#[cfg(windows)]
mod native_owner_record;
