//! The Razer-driver supervisor (managed `SnapTapDriverSupervisor`): the
//! single owner of the selected A/D and F1-F12 hook set, which runs one
//! worker process at a time in a kill-on-close job and is the only role
//! that changes the ownership journals.
//!
//! - `policy`: its pure decisions, pinned by the managed vectors.
//! - `files`: the directory it keeps its records in.
//! - `journal` and `evidence`: the ownership journal it creates and
//!   latches, and the owned-hook evidence its workers write.
//! - `run`: one run over an injected machine, worker launcher, store,
//!   clock and status publisher.
pub(crate) mod evidence;
pub(crate) mod files;
pub(crate) mod journal;
pub(crate) mod policy;
pub(crate) mod run;

#[cfg(test)]
mod tests;
