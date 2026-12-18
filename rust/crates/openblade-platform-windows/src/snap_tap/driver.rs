//! The Razer-driver SnapTap and function-row backend's device contract:
//! the RzCommon hook codec (`protocol`), its closed request set over an
//! injected device file (`transport`) and one subscription's hook ownership
//! (`session`). Pure: the device file, the mutation gate and every check are
//! the caller's. No product role builds it yet.
pub mod protocol;
pub mod session;
pub mod transport;

#[cfg(test)]
mod tests;
