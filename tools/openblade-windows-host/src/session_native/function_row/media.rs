//! The media, Project and Print Screen keys: managed
//! `FunctionRowActionExecutor` sends each through `WindowsSpecialKeyInputSender`
//! (`SendMediaAction` for the media keys, `SendKeyboardShortcut` for "Win+P"
//! and "PrintScreen"), as one `SendInput` call (`key_input`).
use openblade_domain::function_row::Action;
use openblade_platform_windows::{
    agent_diagnostics::NotApplied,
    function_row_hook::executor::{EffectOutcome, MediaEffect},
    key_input::{Sent, Sequence},
};

/// Managed `SendMediaAction`'s virtual keys.
const VOLUME_MUTE: u16 = 0xAD;
const VOLUME_DOWN: u16 = 0xAE;
const VOLUME_UP: u16 = 0xAF;
const NEXT_TRACK: u16 = 0xB0;
const PREVIOUS_TRACK: u16 = 0xB1;
const PLAY_PAUSE: u16 = 0xB3;
/// Managed `SpecialKeyShortcutParser`: "Win" and the letter P for "Win+P",
/// and the named key "PrintScreen".
const WIN: u16 = 0x5B;
const P: u16 = 0x50;
const PRINT_SCREEN: u16 = 0x2C;

/// The keys managed sends for `effect`.
pub(crate) const fn sequence(effect: MediaEffect) -> Sequence {
    match effect {
        MediaEffect::VolumeMute => Sequence::tap(VOLUME_MUTE),
        MediaEffect::VolumeDown => Sequence::tap(VOLUME_DOWN),
        MediaEffect::VolumeUp => Sequence::tap(VOLUME_UP),
        MediaEffect::Project => Sequence::shortcut(P, &[WIN]),
        MediaEffect::PreviousTrack => Sequence::tap(PREVIOUS_TRACK),
        MediaEffect::PlayPause => Sequence::tap(PLAY_PAUSE),
        MediaEffect::NextTrack => Sequence::tap(NEXT_TRACK),
        MediaEffect::PrintScreen => Sequence::shortcut(PRINT_SCREEN, &[]),
    }
}

/// The row action an effect performs.
pub(crate) const fn action(effect: MediaEffect) -> Action {
    match effect {
        MediaEffect::VolumeMute => Action::VolumeMute,
        MediaEffect::VolumeDown => Action::VolumeDown,
        MediaEffect::VolumeUp => Action::VolumeUp,
        MediaEffect::Project => Action::Project,
        MediaEffect::PreviousTrack => Action::PreviousTrack,
        MediaEffect::PlayPause => Action::PlayPause,
        MediaEffect::NextTrack => Action::NextTrack,
        MediaEffect::PrintScreen => Action::PrintScreen,
    }
}

/// Managed `Send` throws unless Windows takes the whole sequence, and its pump
/// goes on after the error. Nothing taken submitted nothing, so the run goes on
/// (`Unsupported`). Part of it may have left a key down with no release, so
/// that is `PossiblySubmitted`; the rest is never sent again.
pub(crate) fn outcome(sent: Sent) -> (EffectOutcome<()>, Option<NotApplied>) {
    match sent {
        Sent::All => (EffectOutcome::Confirmed(()), None),
        Sent::Nothing(error) => (
            EffectOutcome::Unsupported,
            Some(NotApplied::InputRefused(error)),
        ),
        Sent::Partly { inserted, error } => (
            EffectOutcome::PossiblySubmitted,
            Some(NotApplied::InputPartial { inserted, error }),
        ),
    }
}
