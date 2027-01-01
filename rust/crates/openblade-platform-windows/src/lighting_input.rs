//! Current-user adapters of the native Session Agent's lighting input roles.
//!
//! The Agent owns what only the signed-in user's session can read: the
//! default playback endpoint's mute state, its peak meter and the primary
//! display's pixels. These adapters read them and send nothing to the laptop;
//! the Agent role decides what to do with each observation and the Service owns
//! the keyboard (AGENTS.md architecture rules 1 and 2).
//!
//! - [`mute`] watches the default render endpoint's mute state, managed
//!   `WindowsCoreAudioMuteStateSource`, and follows default-device changes.
//! - [`meter`] reads the default render endpoint's peak, managed
//!   `WindowsAudioMeterLightingSampler`.
//! - [`screen`] samples the primary display into a 17 by 6 grid, managed
//!   `WindowsAmbientScreenSampler`.
//!
//! `windows-sys` supplies functions and layouts but no COM interfaces, so the
//! crate's `core_audio` declares the few Core Audio interfaces these adapters
//! call, with the vtable order of the Windows SDK 10.0.26100.0 `mmdeviceapi.h`
//! and `endpointvolume.h`, and implements the two callback objects Core Audio
//! calls back into.
//!
//! COM is initialized on the thread that uses it and released on that thread:
//! the mute watch owns one worker thread, and a [`meter::Meter`] belongs to
//! the thread that opened it.

use crate::core_audio as com;
pub mod meter;
pub mod mute;
pub mod screen;

#[cfg(test)]
mod tests;
