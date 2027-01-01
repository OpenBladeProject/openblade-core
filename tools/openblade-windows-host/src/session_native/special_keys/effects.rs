//! The effects a press has on the user's own desktop: managed
//! `WindowsSpecialKeyInputSender` behind a port, so no test sends input,
//! touches audio or starts a program.
//!
//! - Keys, text and mouse actions are one `SendInput` call each, made only
//!   while this process's desktop has the user's input. While the session is
//!   locked, disconnected or shows a sign-in or elevation screen nothing is
//!   sent, and `SendInput` can reach no other session or desktop. What Windows
//!   took of an incomplete call is reported and never sent again.
//! - An application or website is one file name for the shell, opened under the
//!   same check. The Agent refuses to run elevated (`entry_installed`), so
//!   what it starts is the signed-in user's at normal integrity.
//! - The microphone and the shell can take as long as they like, so each runs
//!   on a thread of its own. The role waits for it before the next press, as
//!   managed's pump does; a stop does not, and a thread left behind finishes
//!   alone and holds nothing of the role's.
use std::io;

use openblade_domain::special_keys::parse_shortcut;
use openblade_platform_windows::{
    agent_diagnostics::{ActionFailure, MicrophoneFailure},
    key_input::{Inject, MouseAction, SendInputInjector, Sent, Sequence, desktop_receives_input},
    microphone_toggle::{ToggleFailure, toggle_microphone},
    shell_launch,
};
use tokio::sync::oneshot;

use super::bindings::is_web_address;

/// One `SendInput` call's worth of input.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Input<'a> {
    Keys(Sequence),
    Text(&'a str),
    Mouse(MouseAction),
}

/// The signed-in user's desktop. Production is `Windows`; tests script it.
pub(super) trait Desktop {
    /// Managed `WindowsInputDesktop.ReceivesInput`.
    fn receives_input(&self) -> bool;
    fn send(&mut self, input: &Input<'_>) -> Sent;
    /// The outer error is of the thread the toggle runs on.
    async fn toggle_microphone(&mut self) -> io::Result<Result<(), ToggleFailure>>;
    /// As `toggle_microphone`; the inner error is the shell's Win32 code.
    async fn open(&mut self, target: &str) -> io::Result<Result<(), u32>>;
}

pub(super) struct Windows;

impl Desktop for Windows {
    fn receives_input(&self) -> bool {
        desktop_receives_input()
    }

    fn send(&mut self, input: &Input<'_>) -> Sent {
        match input {
            Input::Keys(sequence) => SendInputInjector.send(sequence),
            Input::Text(text) => SendInputInjector.text(text),
            Input::Mouse(action) => SendInputInjector.mouse(*action),
        }
    }

    async fn toggle_microphone(&mut self) -> io::Result<Result<(), ToggleFailure>> {
        apart("OpenBlade microphone mute", toggle_microphone).await
    }

    async fn open(&mut self, target: &str) -> io::Result<Result<(), u32>> {
        let target = target.to_owned();
        apart("OpenBlade special-key launch", move || {
            shell_launch::open(&target)
        })
        .await
    }
}

/// Run `work` on a thread of its own and wait for its answer. Dropping the wait
/// leaves the thread to finish alone.
async fn apart<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> io::Result<T> {
    let (answer, answered) = oneshot::channel();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let _ = answer.send(work());
        })?;
    answered
        .await
        .map_err(|_| io::Error::other("the special-key effect ended without an answer"))
}

/// Managed `SendKeyboardShortcut`. The text is parsed before anything is sent.
pub(super) fn shortcut(text: &str, desktop: &mut impl Desktop) -> Result<(), ActionFailure> {
    let shortcut = parse_shortcut(text).map_err(|_| ActionFailure::ValueInvalid)?;
    let sequence = Sequence::shortcut(shortcut.key, shortcut.modifiers());
    send(Input::Keys(sequence), desktop)
}

/// One input to the user's desktop, and nothing to any other.
pub(super) fn send(input: Input<'_>, desktop: &mut impl Desktop) -> Result<(), ActionFailure> {
    if !desktop.receives_input() {
        return Err(ActionFailure::InputElsewhere);
    }
    match desktop.send(&input) {
        Sent::All => Ok(()),
        Sent::Nothing(error) => Err(ActionFailure::InputRefused(error)),
        Sent::Partly { inserted, error } => Err(ActionFailure::InputPartial { inserted, error }),
    }
}

/// Managed `ToggleMicrophoneMute`.
pub(super) async fn microphone(desktop: &mut impl Desktop) -> Result<(), ActionFailure> {
    match desktop.toggle_microphone().await {
        Err(error) => Err(ActionFailure::EffectLost(error.kind())),
        Ok(result) => result.map_err(|failure| {
            ActionFailure::Microphone(match failure {
                ToggleFailure::NoMicrophone => MicrophoneFailure::Missing,
                ToggleFailure::Failed(code) => MicrophoneFailure::Failed(code),
                ToggleFailure::NotRetained => MicrophoneFailure::NotRetained,
            })
        }),
    }
}

/// Managed `Launch(target, requireWebAddress)`.
pub(super) async fn launch(
    target: &str,
    website: bool,
    desktop: &mut impl Desktop,
) -> Result<(), ActionFailure> {
    if website && !is_web_address(target) {
        return Err(ActionFailure::ValueInvalid);
    }
    if !desktop.receives_input() {
        return Err(ActionFailure::InputElsewhere);
    }
    match desktop.open(target).await {
        Err(error) => Err(ActionFailure::EffectLost(error.kind())),
        Ok(result) => result.map_err(ActionFailure::LaunchRefused),
    }
}

#[cfg(test)]
pub(super) mod tests;
