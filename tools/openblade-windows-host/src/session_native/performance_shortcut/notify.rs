//! The Tray notification of a shortcut: managed
//! `WindowsTrayPerformanceShortcutNotificationSink` over the current user's
//! registered `PerformanceShortcutNotification` message. The selected preset
//! and an applied cycle post `CurrentMode`, a failure posts `Failed`; a blank
//! message posts nothing. A failed registration leaves the null sink, and a
//! failed post is reported without failing the shortcut, as managed does.
use openblade_domain::performance_shortcut::chain::selected_preset;
use openblade_platform_windows::{
    agent_diagnostics::{Event, PerformanceShortcutNotice as Notice},
    tray_message::TrayMessage,
};
use openblade_windows_host::session_events::{
    EventEndpoint, PerformanceNotificationKind, PerformanceSignal,
};

/// One registered Tray message.
pub(crate) trait Broadcast: Send + Sync {
    /// Post `value` as `wParam`; the error is the Win32 error code.
    fn post(&self, value: usize) -> Result<(), u32>;
}

impl Broadcast for TrayMessage {
    fn post(&self, value: usize) -> Result<(), u32> {
        TrayMessage::post(self, value)
    }
}

/// Managed `IPerformanceShortcutNotificationSink`.
pub(crate) struct Notifier {
    message: Option<Box<dyn Broadcast>>,
    record: fn(Event),
}

impl Notifier {
    /// Managed `CreateBestEffort`: a failed registration is recorded and
    /// leaves the null sink.
    pub(crate) fn best_effort(created: Result<Box<dyn Broadcast>, u32>, record: fn(Event)) -> Self {
        let message = created
            .inspect_err(|&error| {
                record(Event::PerformanceShortcut(Notice::NotificationUnavailable(
                    error,
                )));
            })
            .ok();
        Self { message, record }
    }

    /// The current user's `PerformanceShortcutNotificationMessageName`, from
    /// this process's token user and session as managed `Program` derives it.
    pub(crate) fn current_user(record: fn(Event)) -> Self {
        use crate::windows_token::{Identity, process_token};
        let created = process_token()
            .and_then(|token| Identity::read(&token))
            .map_err(|error| error.raw_os_error().map_or(0, |code| code as u32))
            .and_then(|identity| {
                let name = EventEndpoint::new(&identity.sid, identity.session)
                    .performance_shortcut_notification;
                TrayMessage::register(&name).map(|message| Box::new(message) as Box<dyn Broadcast>)
            });
        Self::best_effort(created, record)
    }

    fn send(&self, signal: PerformanceSignal) {
        let (Some(message), Some(value)) = (&self.message, signal.encode()) else {
            return;
        };
        if let Err(error) = message.post(value) {
            (self.record)(Event::PerformanceShortcut(
                Notice::NotificationNotDelivered(error),
            ));
        }
    }

    /// Managed `ShowSelected`: an undefined preset posts nothing.
    pub(crate) fn selected(&self, preset: i32) {
        if let Ok(preset) = u8::try_from(preset) {
            self.send(PerformanceSignal {
                kind: PerformanceNotificationKind::CurrentMode,
                preset: Some(preset),
            });
        }
    }

    /// Managed `ShowApplied`: the preset the Service's message names, if any.
    pub(crate) fn applied(&self, message: &str) {
        if message.trim().is_empty() {
            return;
        }
        self.send(PerformanceSignal {
            kind: PerformanceNotificationKind::CurrentMode,
            preset: selected_preset(message).and_then(|preset| u8::try_from(preset).ok()),
        });
    }

    /// Managed `ShowFailed`.
    pub(crate) fn failed(&self, message: &str) {
        if message.trim().is_empty() {
            return;
        }
        self.send(PerformanceSignal {
            kind: PerformanceNotificationKind::Failed,
            preset: None,
        });
    }
}
