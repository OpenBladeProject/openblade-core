//! Current-user keyboard lighting roles of the native Session Agent. The
//! Service owns the keyboard; these roles observe what only the signed-in
//! user's session can, and send the Service typed requests it already serves
//! (AGENTS.md architecture rules 1 and 2).
pub(super) mod suppression;
