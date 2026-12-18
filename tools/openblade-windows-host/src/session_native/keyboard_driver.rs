//! The Razer keyboard-driver backend shared by SnapTap and the function row
//! (managed `RazerSnapTapDriverAdmission` and its supervisor). Only fresh
//! read-only endpoint admission is ported so far, over an injected snapshot
//! supplier; no role resolves an endpoint or opens the driver yet.
pub(crate) mod admission;
