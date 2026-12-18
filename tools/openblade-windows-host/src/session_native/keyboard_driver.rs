//! The Razer keyboard-driver backend shared by SnapTap and the function row
//! (managed `RazerSnapTapDriverAdmission` and its supervisor). Only fresh
//! read-only endpoint admission over an injected snapshot supplier and the
//! worker that owns one subscription are ported; no role builds either yet.
pub(crate) mod admission;
pub(crate) mod worker;
