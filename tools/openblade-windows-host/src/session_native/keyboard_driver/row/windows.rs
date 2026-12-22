//! The driver worker's function-row context over Windows parts: the relay to
//! its own Agent, the pump injecting through `SendInput`, and the Raw Input
//! subscriptions of the process's one keyboard sink.
use std::{io, sync::Arc, time::Instant};

use openblade_domain::function_row::Device;
use openblade_platform_windows::{
    key_input::SendInputInjector,
    reactive_input::{Interest, watch_input, watch_keyboards_caught_up},
    snap_tap::driver::delivery::feed,
};

use super::{
    actions::{Actions, Leased},
    observer::{Lease, RowObserver, SourceEnd, feed_input, fn_input, opened, reads_report_fn},
    pump::ThreadPump,
};
use crate::session_native::{
    function_key::{FunctionKey, classify},
    keyboard_driver::{
        context::Context, process::Process, relay::windows::connect, worker::Unavailable,
    },
};

/// The context the worker runs.
pub(crate) type WindowsRow = Context<RowObserver, ThreadPump<Leased, SendInputInjector>>;

fn unavailable(error: &io::Error) -> Unavailable {
    Unavailable {
        native_error: error.raw_os_error().map(|code| code as u32),
    }
}

/// Managed `new FunctionRowDriverContext(profile)` for `device`, in the
/// worker of `supervisor`.
pub(crate) fn context(supervisor: &Process, device: Device) -> Result<WindowsRow, Unavailable> {
    let connection = connect(supervisor, device).map_err(|error| unavailable(&error))?;
    let lease = Lease::new(connection.shared, device, Arc::new(Instant::now));
    let source = Arc::new(SourceEnd::default());
    let (sender, delivery) = feed();
    let key = reads_report_fn(device).then(|| Arc::new(FunctionKey::default()));
    let fn_watch = match &key {
        Some(key) => {
            let generation = key.started();
            Some(
                watch_input(
                    Interest::KEYS_AND_HID,
                    move |path| classify(path).filter(|named| *named == device),
                    fn_input(Arc::clone(key), generation, Arc::clone(&source)),
                    opened(Arc::clone(&source)),
                )
                .map_err(|code| Unavailable {
                    native_error: Some(code),
                })?,
            )
        }
        None => None,
    };
    let marks = sender.clone();
    let feed_watch = watch_keyboards_caught_up(
        |_| Some(()),
        feed_input(sender, Arc::clone(&source)),
        move || marks.mark_caught_up(),
        opened(Arc::clone(&source)),
    )
    .map_err(|code| Unavailable {
        native_error: Some(code),
    })?;
    let pump = ThreadPump::start(
        Actions::new(
            Leased::new(connection.client, lease.clone()),
            SendInputInjector,
        ),
        lease.clone(),
    )
    .map_err(|error| unavailable(&error))?;
    let observer = RowObserver::new(
        lease,
        key,
        source,
        delivery,
        Box::new((fn_watch, feed_watch)),
    );
    Ok(Context::new(device, observer, pump))
}
