//! The Razer-driver SnapTap and function-row backend's device contract and
//! worker parts: the RzCommon hook codec (`protocol`), its closed request
//! set over an injected device file (`transport`), one subscription's hook
//! ownership (`session`), last-pressed A/D priority over intercepted strokes
//! (`priority`), the output that tracks what Windows holds down (`output`),
//! the Raw Input delivery check (`delivery`), the progress record
//! (`progress`) and the guardian's owned-hook restoration (`restore`).
//! They are pure: the device file, the mutation gate, Raw Input and every
//! check are the caller's. `native` is the Windows device file and
//! mutation gate. No product role builds any of it yet.
pub mod delivery;
#[cfg(windows)]
pub mod native;
pub mod output;
pub mod priority;
pub mod progress;
pub mod protocol;
pub mod restore;
pub mod session;
pub mod transport;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod worker_tests;
