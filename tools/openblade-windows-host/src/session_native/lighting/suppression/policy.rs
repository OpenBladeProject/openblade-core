//! The rules of managed `ServiceLightingIdlePolicyLoop` as pure functions:
//! what the Service should hold for a policy, the user's idle time and the
//! display state, and when to look again.
use std::time::Duration;

/// Managed `PollInterval`: the activity response while suppressed, and the
/// shortest sleep before the idle boundary.
pub(super) const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// Managed `UnavailableIdleRetryInterval`: after an unreadable idle time, a
/// failed request or a failed display subscription.
pub(super) const RETRY_INTERVAL: Duration = Duration::from_secs(5);

/// Managed `LightingPowerPolicy`. The default is managed's `Disabled`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Policy {
    pub(super) turn_off_when_display_turns_off: bool,
    /// 1 to 60 minutes.
    pub(super) idle_timeout_minutes: Option<u8>,
}

impl Policy {
    fn idle_timeout(self) -> Option<Duration> {
        self.idle_timeout_minutes
            .map(|minutes| Duration::from_secs(u64::from(minutes) * 60))
    }

    /// Managed reads the idle time only for a policy with a timeout.
    pub(super) fn reads_idle(self) -> bool {
        self.idle_timeout_minutes.is_some()
    }
}

/// Managed `LightingSuppressionReason`, as its wire value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Reason {
    DisplayOff = 0,
    UserIdle = 1,
}

impl Reason {
    pub(super) fn wire(self) -> i32 {
        self as i32
    }
}

/// What the rules want the Service to hold. `display` is `None` until the
/// display state is known, and then nothing is requested for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Wanted {
    pub(super) idle: bool,
    pub(super) display: Option<bool>,
}

/// Managed `shouldSuppress` and `shouldSuppressForDisplay`. `idle` is the
/// user's idle time, read only when the policy has a timeout.
pub(super) fn wanted(policy: Policy, idle: Option<Duration>, display_on: Option<bool>) -> Wanted {
    Wanted {
        idle: policy
            .idle_timeout()
            .zip(idle)
            .is_some_and(|(timeout, elapsed)| elapsed >= timeout),
        display: display_on.map(|on| policy.turn_off_when_display_turns_off && !on),
    }
}

/// Managed `NextEvaluationDelay`: how long to sleep before the idle time
/// must be read again, or `None` to wait for a policy change, as a policy
/// without a timeout never needs the clock.
pub(super) fn next_evaluation(
    policy: Policy,
    idle: Option<Duration>,
    suppressed: bool,
) -> Option<Duration> {
    let timeout = policy.idle_timeout()?;
    let Some(idle) = idle else {
        return Some(RETRY_INTERVAL);
    };
    if suppressed {
        // Once the keyboard is off, keep the one-second activity response so
        // the first user input restores it promptly.
        return Some(POLL_INTERVAL);
    }
    // Managed subtracts without a floor; a negative remainder is under the
    // poll interval too.
    let remaining = timeout.saturating_sub(idle);
    Some(if remaining <= POLL_INTERVAL {
        POLL_INTERVAL
    } else {
        remaining
    })
}

/// Managed `WindowsSessionDisplayStateSource.ClassifyDisplayOn` over a
/// `GUID_SESSION_DISPLAY_STATUS` value: off, on or dimmed; anything else is
/// not a display state.
pub(super) fn classify_display(value: u32) -> Option<bool> {
    match value {
        0 => Some(false),
        1 | 2 => Some(true),
        _ => None,
    }
}
