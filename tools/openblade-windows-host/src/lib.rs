//! Development contracts for the Windows host.

// `native_package.rs` compiles into this library and into the Service. This
// lets both copies name the client's guardian image by one path.
#[cfg(all(windows, feature = "service-fan-stop-guardian-client-v1"))]
extern crate self as openblade_windows_host;

pub mod configuration;
pub mod cpu_worker;
pub mod json_object;
pub mod session_events;

#[cfg(windows)]
pub fn valid_dev_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(windows)]
pub mod configuration_writer;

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
// The readers the guardian's temperature source shares with the Service:
// the GPU sampler behind the NVML gate, the CPU temperature helper's PawnIO
// admission and the installed-driver trust both need. The Service compiles
// the same files into its own binary (`installed_main.rs`), and the two
// never build together, so a build holds one copy. Compiling them into the
// crate that hosts each process keeps their `cfg(test)` stubs in that
// crate's own tests: no test build of either compiles the NVML loader or
// WinVerifyTrust.
#[cfg(all(windows, feature = "service-fan-stop-guardian-host-v1"))]
// The Razer API package binding is the Service's display-brightness lane's.
#[allow(dead_code)]
mod driver_trust;
#[cfg(all(windows, feature = "service-fan-stop-guardian-v1"))]
pub mod fan_stop_owner;
#[cfg(all(windows, feature = "service-fan-stop-guardian-host-v1"))]
mod gpu_sampler;
#[cfg(all(windows, feature = "service-fan-stop-guardian-host-v1"))]
mod nvml_library;
#[cfg(all(windows, feature = "service-fan-stop-guardian-host-v1"))]
mod pawnio;
// The guardian process: its proxy and owner roles, with the Windows host
// composed into the owner. The Service's guardian client compiles only its
// command line and store wire (`launch`, `store`).
#[cfg(all(
    windows,
    any(
        feature = "service-fan-stop-guardian-host-v1",
        feature = "service-fan-stop-guardian-client-v1"
    )
))]
pub mod fan_stop_process;
// What both ends of the guardian pipe share: one overlapped transfer and
// the child-process launch with an explicit inherited-handle list.
#[cfg(all(
    windows,
    any(
        feature = "service-fan-stop-guardian-host-v1",
        feature = "service-fan-stop-guardian-client-v1"
    )
))]
mod child_process;
#[cfg(all(
    windows,
    any(
        feature = "service-fan-stop-guardian-host-v1",
        feature = "service-fan-stop-guardian-client-v1"
    )
))]
mod overlapped;
// The guardian pipe's SYSTEM-only descriptor.
#[cfg(all(windows, feature = "service-fan-stop-guardian-client-v1"))]
#[allow(dead_code)] // The client takes the descriptor only.
mod pipe_primitives;
// The Service's guardian client contract: the trait its Fan Stop backend
// drives, the types they share and a scripted client for tests. The Windows
// client behind it launches the guardian process; nothing here does.
#[cfg(all(windows, feature = "service-fan-stop-guardian-client-v1"))]
pub mod fan_stop_client;
// The guardian store: the Service reads its reservation at start, and the
// guardian keeps its run roots in it.
#[cfg(all(
    windows,
    any(
        feature = "service-fan-stop-v1",
        feature = "service-fan-stop-guardian-host-v1"
    )
))]
pub mod fan_stop_store;

// The guardian's installation checks: LocalSystem and the protected installed
// image, which the guardian and the Service's client both require.
#[cfg(all(
    windows,
    any(
        feature = "service-fan-stop-guardian-host-v1",
        feature = "service-fan-stop-guardian-client-v1"
    )
))]
mod guardian_installation;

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

#[cfg(all(windows, feature = "service-thermal-mutation-v1"))]
#[allow(dead_code)] // The Service alone reads and deletes read runs with these.
mod held_file;
#[cfg(windows)]
mod native_owner_record;
#[cfg(all(windows, feature = "service-thermal-mutation-v1"))]
#[allow(dead_code)]
mod sealed_files;
