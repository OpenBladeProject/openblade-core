//! The input stage: managed `WindowsReactiveKeyboardSource`'s performance
//! shortcut paths over the platform crate's shared Raw Input sink.
//!
//! Each packet is routed as managed `ProcessHid` and `ProcessKeyboard` route
//! it:
//! - an Fn-layer report first feeds the RZ09-0528 Fn correlator (`ObserveHid`),
//!   then the special-key decoder, whose M4 press ends the packet when the
//!   special keys override M4; an RZ09-0528 report ends there, and an
//!   RZ09-0581 report reaches its performance decoder (the button and Fn+P);
//! - a key feeds the RZ09-0528 Fn+P correlator, then, for the RZ09-0581, its
//!   Fn+P key path.
//!
//! The RZ09-0581's Fn comes from its function report itself and, for the
//! keyboard report and the key, from the Agent's one Fn observer, which the
//! function row and the special keys read too. The RZ09-0528 keeps its own
//! Fn, as managed's correlator does, and forgets it whenever it is not
//! admitted or a reset was requested. The special-key decoder runs here only
//! to know when M4 was pressed: it keeps no state the special keys read.
//!
//! The sink runs for the whole life of the role, as managed's source runs for
//! the whole loop, and a fresh sink starts with fresh decoders.
use std::{
    io,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering::AcqRel, Ordering::Acquire, Ordering::Release},
    },
};

use openblade_domain::{
    function_row::Device,
    performance_shortcut::input::{Rz09_0528, Rz09_0581, Source as Shortcut},
    special_keys::{SLOT_COUNT, Slot, fn_layer_trigger},
};
use openblade_platform_windows::{
    agent_diagnostics::PerformanceShortcutNotice as Notice,
    reactive_input::{Event, Reset},
};
use tokio::{
    sync::{mpsc, watch},
    time::{Instant, sleep_until},
};

use crate::session_native::{
    feature_lifetime::stopped,
    function_key::{FunctionKey, RETRY, Reader, Source},
};

/// Whether the special keys override M4 of `device` now: a press they
/// publish ends the packet before the performance decoder.
pub(crate) type M4Override = Arc<dyn Fn(Device) -> bool + Send + Sync>;

/// What the status side tells the input stage.
#[derive(Default)]
pub(crate) struct Gate {
    /// Managed `IsRz090528FunctionPAdmitted`.
    admitted: AtomicBool,
    /// Managed `Rz090528FunctionPInputState.RequestReset`: applied by the sink
    /// before its next packet.
    reset: AtomicBool,
}

impl Gate {
    pub(super) fn admit(&self, admitted: bool) {
        self.admitted.store(admitted, Release);
    }

    pub(super) fn request_reset(&self) {
        self.reset.store(true, Release);
    }

    #[cfg(test)]
    pub(super) fn admitted(&self) -> bool {
        self.admitted.load(Acquire)
    }
}

/// The decoders of one sink.
#[derive(Default)]
pub(super) struct Decoders {
    rz09_0581: Rz09_0581,
    rz09_0528: Rz09_0528,
    /// The special-key decoder's held keys, for its M4 edge.
    special: [bool; SLOT_COUNT],
}

/// What one packet decodes to, on the sink's thread.
pub(super) fn decode(
    decoders: &mut Decoders,
    gate: &Gate,
    function_key: &FunctionKey,
    m4_override: Option<&M4Override>,
    event: &Event<Device>,
) -> Option<Shortcut> {
    if gate.reset.swap(false, AcqRel) {
        decoders.rz09_0528.reset();
    }
    let admitted = gate.admitted.load(Acquire);
    match event {
        Event::Hid(hid) => {
            let report = hid.report.bytes();
            decoders
                .rz09_0528
                .report(Some(hid.device), report, admitted);
            // Only M4 matters here, and a function report carries its own Fn.
            let mut fn_now = function_key.pressed();
            let special =
                fn_layer_trigger(Some(hid.device), report, &mut fn_now, &mut decoders.special);
            if special == Some(Slot::M4)
                && m4_override.is_some_and(|overrides| overrides(hid.device))
            {
                return None;
            }
            match hid.device {
                Device::Rz09_0581 => decoders.rz09_0581.report(report, function_key.pressed()),
                Device::Rz09_0528 | Device::Rz09_0484 => None,
            }
        }
        Event::Key(key) => {
            let rz09_0528 = decoders.rz09_0528.key(
                Some(key.device),
                key.make_code,
                key.flags,
                key.virtual_key,
                admitted,
            );
            if rz09_0528.is_some() {
                return rz09_0528;
            }
            match key.device {
                Device::Rz09_0581 => {
                    decoders
                        .rz09_0581
                        .key(key.make_code, key.flags, function_key.pressed())
                }
                Device::Rz09_0528 | Device::Rz09_0484 => None,
            }
        }
        // Managed resets the correlator after a failed packet and a device
        // change. A session change resets it too, and the M4 edge with it, as
        // the special keys forget their held keys there.
        Event::Reset(Reset::PacketFailed | Reset::DeviceChanged) => {
            decoders.rz09_0528.reset();
            None
        }
        Event::Reset(Reset::Session) => {
            decoders.rz09_0528.reset();
            decoders.special = [false; SLOT_COUNT];
            None
        }
        Event::Ended => None,
    }
}

enum Signal {
    Opened(Result<(), u32>),
    Ended,
}

struct Unwant<'a>(&'a FunctionKey);

impl Drop for Unwant<'_> {
    fn drop(&mut self) {
        self.0.want(Reader::PerformanceShortcut, false);
    }
}

/// Keep one sink running until `stop`, handing each shortcut to `publish`.
/// A sink that cannot start, or ends before it is stopped, is reported once
/// while it repeats and started again after [`RETRY`] with fresh decoders.
pub(super) async fn supervise<S: Source>(
    mut source: S,
    gate: &Arc<Gate>,
    function_key: &Arc<FunctionKey>,
    m4_override: Option<M4Override>,
    publish: Arc<dyn Fn(Shortcut) + Send + Sync>,
    stop: &mut watch::Receiver<bool>,
    mut report: impl FnMut(Notice),
) -> io::Result<()> {
    function_key.want(Reader::PerformanceShortcut, true);
    let _unwant = Unwant(function_key);
    let (signals, mut received) = mpsc::unbounded_channel::<(u64, Signal)>();
    let mut handle: Option<S::Watch> = None;
    let mut generation = 0_u64;
    let mut retry: Option<Instant> = None;
    let mut last: Option<Notice> = None;
    let mut note = |last: &mut Option<Notice>, notice: Notice| {
        if last.replace(notice) != Some(notice) {
            report(notice);
        }
    };
    loop {
        let now = Instant::now();
        if handle.is_none() && retry.is_none_or(|retry| retry <= now) {
            generation += 1;
            let current = generation;
            let sink = {
                let decoders = Mutex::new(Decoders::default());
                let (gate, function_key, m4_override, publish, signals) = (
                    Arc::clone(gate),
                    Arc::clone(function_key),
                    m4_override.clone(),
                    Arc::clone(&publish),
                    signals.clone(),
                );
                Box::new(move |event: Event<Device>| {
                    if matches!(event, Event::Ended) {
                        let _ = signals.send((current, Signal::Ended));
                        return;
                    }
                    // Only the sink's thread takes it; a panic left nothing half-done.
                    let mut decoders = decoders.lock().unwrap_or_else(PoisonError::into_inner);
                    if let Some(shortcut) = decode(
                        &mut decoders,
                        &gate,
                        &function_key,
                        m4_override.as_ref(),
                        &event,
                    ) {
                        publish(shortcut);
                    }
                })
            };
            let opened = {
                let signals = signals.clone();
                Box::new(move |result| {
                    let _ = signals.send((current, Signal::Opened(result)));
                })
            };
            match source.start(sink, opened) {
                Ok(watch) => handle = Some(watch),
                Err(code) => {
                    retry = Some(now + RETRY);
                    note(&mut last, Notice::InputFailed(code));
                }
            }
        }
        let deadline = handle.is_none().then_some(retry).flatten();
        tokio::select! {
            biased;
            () = stopped(stop) => return Ok(()),
            signal = received.recv() => {
                // The sender lives as long as this loop.
                let Some((from, signal)) = signal else { return Ok(()) };
                if handle.is_some() && from == generation {
                    let lost = match signal {
                        Signal::Opened(Ok(())) => {
                            last = None;
                            None
                        }
                        Signal::Opened(Err(code)) => Some(Notice::InputFailed(code)),
                        Signal::Ended => Some(Notice::InputEnded),
                    };
                    if let Some(notice) = lost {
                        handle = None;
                        retry = Some(Instant::now() + RETRY);
                        note(&mut last, notice);
                    }
                }
            }
            () = async {
                match deadline {
                    Some(deadline) => sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            } => (),
        }
    }
}

#[cfg(test)]
mod tests;
