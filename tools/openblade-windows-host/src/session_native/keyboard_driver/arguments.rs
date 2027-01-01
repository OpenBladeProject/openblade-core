//! The input helper's argument grammar (managed `InputHelperCommandLine`):
//! `--snap-tap-input <agent> [backend [features [explicit-retry]]]` starts
//! the supervisor, `--snap-tap-driver-worker <supervisor> [features]` its
//! worker. The managed vectors' `args` rows pin it.
use std::ffi::OsString;

use crate::session_native::driver_journal::Features;

pub(crate) const INPUT: &str = "--snap-tap-input";
pub(crate) const WORKER: &str = "--snap-tap-driver-worker";
pub(crate) const RETRY: &str = "explicit-retry";
pub(crate) const RAZER_DRIVER: &str = "razer-driver";
const WINDOWS_HOOK: &str = "windows-hook";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    /// The supervisor (managed `SnapTapInputHost`).
    Input,
    /// Its worker (managed `SnapTapDriverLoop`).
    Worker,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Backend {
    WindowsHook,
    RazerDriver,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Arguments {
    pub(crate) mode: Mode,
    pub(crate) parent: u32,
    pub(crate) backend: Backend,
    pub(crate) features: Features,
    pub(crate) retry: bool,
}

/// Managed `FeaturesArgument`; none for an empty or undefined set.
pub(crate) fn features_argument(features: Features) -> Option<&'static str> {
    match features {
        Features::SNAP_TAP => Some("snap-tap"),
        Features::FUNCTION_ROW => Some("function-row"),
        Features::BOTH => Some("snap-tap-and-function-row"),
        _ => None,
    }
}

fn parse_features(value: &str) -> Features {
    match value {
        "snap-tap" => Features::SNAP_TAP,
        "function-row" => Features::FUNCTION_ROW,
        "snap-tap-and-function-row" => Features::BOTH,
        _ => Features(0),
    }
}

/// `int.TryParse(value, NumberStyles.None)`: ASCII digits only.
fn parse_process(value: &str) -> Option<u32> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let parsed: i32 = value.bytes().try_fold(0i32, |sum, digit| {
        sum.checked_mul(10)?.checked_add(i32::from(digit - b'0'))
    })?;
    u32::try_from(parsed).ok().filter(|parent| *parent > 0)
}

/// Managed `TryParse` over the arguments after the image path.
pub(crate) fn parse(arguments: &[OsString]) -> Option<Arguments> {
    let arguments: Vec<&str> = arguments
        .iter()
        .map(|argument| argument.to_str())
        .collect::<Option<_>>()?;
    let count = arguments.len();
    if !(2..=5).contains(&count) {
        return None;
    }
    let mode = match arguments[0] {
        INPUT => Mode::Input,
        WORKER => Mode::Worker,
        _ => return None,
    };
    let parent = parse_process(arguments[1])?;
    let mut features = Features::SNAP_TAP;
    let mut backend = Backend::RazerDriver;
    let mut retry = false;
    if mode == Mode::Worker {
        if count > 3 {
            return None;
        }
        if count == 3 {
            features = parse_features(arguments[2]);
        }
    } else {
        if count >= 3 {
            backend = match arguments[2] {
                WINDOWS_HOOK => Backend::WindowsHook,
                RAZER_DRIVER => Backend::RazerDriver,
                _ => return None,
            };
        }
        if count >= 4 {
            if backend != Backend::RazerDriver {
                return None;
            }
            features = parse_features(arguments[3]);
        }
        if count == 5 {
            if arguments[4] != RETRY {
                return None;
            }
            retry = true;
        }
    }
    (features != Features(0)).then_some(Arguments {
        mode,
        parent,
        backend,
        features,
        retry,
    })
}

/// The helper's arguments for a launch by the Agent `parent`.
pub(crate) fn helper(parent: u32, features: Features, retry: bool) -> Option<Vec<String>> {
    let mut arguments = vec![
        INPUT.to_owned(),
        parent.to_string(),
        RAZER_DRIVER.to_owned(),
        features_argument(features)?.to_owned(),
    ];
    if retry {
        arguments.push(RETRY.to_owned());
    }
    Some(arguments)
}

/// The worker's arguments for a launch by the supervisor `parent`, with the
/// features the Agent requested before admission.
pub(crate) fn worker(parent: u32, features: Features) -> Option<Vec<String>> {
    Some(vec![
        WORKER.to_owned(),
        parent.to_string(),
        features_argument(features)?.to_owned(),
    ])
}
