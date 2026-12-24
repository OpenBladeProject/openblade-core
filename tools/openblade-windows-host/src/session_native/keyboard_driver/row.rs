//! The driver worker's function-row parts (managed `FunctionRowDriverContext`'s
//! pump and observer), which `context::Context` composes:
//!
//! - `queue`: managed `FunctionRowInputPump`'s bounded queue.
//! - `actions`: managed `FunctionRowActionExecutor`, over the platform
//!   crate's executor, the Agent's relay and `SendInput`.
//! - `pump`: the queue's thread, running every edge and reset through the
//!   action guard.
//! - `observer`: the relay's leased status for the exact device, the
//!   report-4 Fn observer and the delivery feed.
//! - `blade18`: the RZ09-0484's own Fn source.
//! - `windows`: the context over Windows parts.
//!
//! Every part is injected, so the tests drive them without a device, a
//! relay or Raw Input.
pub(crate) mod actions;
pub(crate) mod blade18;
pub(crate) mod observer;
pub(crate) mod pump;
pub(crate) mod queue;
#[cfg(not(test))]
pub(crate) mod windows;

#[cfg(test)]
mod tests;
