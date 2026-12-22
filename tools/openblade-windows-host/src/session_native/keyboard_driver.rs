//! The Razer keyboard-driver backend shared by SnapTap and the function row
//! (managed `RazerSnapTapDriverAdmission`, its supervisor and the Agent's
//! `SnapTapProcessCoordinator` for the RazerDriver backend): fresh read-only
//! endpoint admission over an injected snapshot supplier, the Windows
//! supplier, the worker that owns one subscription, the supervisor that runs
//! the workers, the helper's arguments, the preference union and the Agent's
//! coordinator of the one helper.
pub(crate) mod admission;
pub(crate) mod arguments;
// Only a build with the function row runs it (`row`).
#[cfg_attr(not(any(test, feature = "agent-function-row-v1")), allow(dead_code))]
pub(crate) mod context;
pub(crate) mod coordinator;
pub(crate) mod device;
#[cfg(all(feature = "agent-snap-tap-driver-v1", not(test)))]
pub(crate) mod host;
pub(crate) mod preference;
#[cfg(feature = "agent-snap-tap-driver-v1")]
pub(crate) mod process;
#[cfg(feature = "agent-snap-tap-driver-v1")]
pub(crate) mod publish;
// The function row's Service relay between the worker and the Agent.
#[cfg(all(
    feature = "agent-snap-tap-driver-v1",
    feature = "agent-function-row-v1"
))]
pub(crate) mod relay;
#[cfg(all(feature = "agent-snap-tap-driver-v1", not(test)))]
pub(crate) mod role;
// The worker's function-row pump and observer over the relay.
#[cfg(all(
    feature = "agent-snap-tap-driver-v1",
    feature = "agent-function-row-v1"
))]
pub(crate) mod row;
pub(crate) mod supervisor;
#[cfg(not(test))]
pub(crate) mod supplier;
#[cfg(all(feature = "agent-snap-tap-driver-v1", not(test)))]
pub(crate) mod system;
pub(crate) mod worker;
