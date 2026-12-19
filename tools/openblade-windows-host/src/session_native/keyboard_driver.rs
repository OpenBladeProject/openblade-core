//! The Razer keyboard-driver backend shared by SnapTap and the function row
//! (managed `RazerSnapTapDriverAdmission` and its supervisor). Only fresh
//! read-only endpoint admission over an injected snapshot supplier, the
//! Windows supplier and the worker that owns one subscription are ported; no
//! role builds them yet.
pub(crate) mod admission;
pub(crate) mod supervisor;
#[cfg(not(test))]
pub(crate) mod supplier;
pub(crate) mod worker;
