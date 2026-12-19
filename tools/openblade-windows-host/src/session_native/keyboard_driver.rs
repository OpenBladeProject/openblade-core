//! The Razer keyboard-driver backend shared by SnapTap and the function row
//! (managed `RazerSnapTapDriverAdmission`, its supervisor and the Agent's
//! `SnapTapProcessCoordinator` for the RazerDriver backend): fresh read-only
//! endpoint admission over an injected snapshot supplier, the Windows
//! supplier, the worker that owns one subscription, the supervisor that runs
//! the workers, the helper's arguments, the preference union and the Agent's
//! coordinator of the one helper.
pub(crate) mod admission;
pub(crate) mod arguments;
pub(crate) mod coordinator;
pub(crate) mod preference;
pub(crate) mod supervisor;
#[cfg(not(test))]
pub(crate) mod supplier;
pub(crate) mod worker;
