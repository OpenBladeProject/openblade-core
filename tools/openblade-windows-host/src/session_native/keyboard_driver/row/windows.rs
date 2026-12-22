//! The driver worker's function-row context over Windows parts: the relay to
//! its own Agent, the pump injecting through `SendInput`, and the Raw Input
//! subscriptions of the process's one keyboard sink.
use std::{io, sync::Arc, time::Instant};

use openblade_domain::{default_fn_layer::catalog::is_profile_device_path, function_row::Device};
use openblade_platform_windows::{
    function_row_hook::keyboard_profile,
    key_input::SendInputInjector,
    reactive_input::{Interest, Watch, device_named, watch_input, watch_keyboards_caught_up},
    snap_tap::driver::delivery::feed,
};

use super::{
    actions::{Actions, Leased},
    blade18::{self, Blade18Fn, Place},
    observer::{FnKey, Lease, RowObserver, SourceEnd, blade18_input, feed_input, fn_input, opened},
    pump::ThreadPump,
};
use crate::session_native::{
    function_key::{FunctionKey, classify},
    keyboard_driver::{
        context::Context, process::Process, relay::windows::connect, worker::Unavailable,
    },
    snap_tap::system::active_console,
};

/// The context the worker runs.
pub(crate) type WindowsRow = Context<RowObserver, ThreadPump<Leased, SendInputInjector>>;

fn unavailable(error: &io::Error) -> Unavailable {
    Unavailable {
        native_error: error.raw_os_error().map(|code| code as u32),
    }
}

fn unwatched(code: u32) -> Unavailable {
    Unavailable {
        native_error: Some(code),
    }
}

/// The Fn source of `device` and its Raw Input subscription.
fn fn_source(
    device: Device,
    lease: &Lease,
    source: &Arc<SourceEnd>,
) -> Result<(FnKey, Watch), Unavailable> {
    let opened = opened(Arc::clone(source));
    match device {
        Device::Rz09_0581 | Device::Rz09_0528 => {
            let key = Arc::new(FunctionKey::default());
            let generation = key.started();
            let watch = watch_input(
                Interest::KEYS_AND_HID,
                move |path| classify(path).filter(|named| *named == device),
                fn_input(Arc::clone(&key), generation, Arc::clone(source)),
                opened,
            )
            .map_err(unwatched)?;
            Ok((FnKey::Report(key), watch))
        }
        Device::Rz09_0484 => {
            let profile = blade18::profile();
            let place = Place {
                local: Box::new(active_console),
                expected: Box::new(move |collection| {
                    device_named(collection, |path| is_profile_device_path(path, profile))
                }),
            };
            let key = Arc::new(Blade18Fn::new(lease.clone(), place));
            let watch = watch_input(
                Interest::KEYS_AND_HID,
                keyboard_profile,
                blade18_input(Arc::clone(&key), Arc::clone(source)),
                opened,
            )
            .map_err(unwatched)?;
            Ok((FnKey::Blade18(key), watch))
        }
    }
}

/// Managed `new FunctionRowDriverContext(profile)` for `device`, in the
/// worker of `supervisor`.
pub(crate) fn context(supervisor: &Process, device: Device) -> Result<WindowsRow, Unavailable> {
    let connection = connect(supervisor, device).map_err(|error| unavailable(&error))?;
    let lease = Lease::new(connection.shared, device, Arc::new(Instant::now));
    let source = Arc::new(SourceEnd::default());
    let (sender, delivery) = feed();
    let (key, fn_watch) = fn_source(device, &lease, &source)?;
    let marks = sender.clone();
    let feed_watch = watch_keyboards_caught_up(
        |_| Some(()),
        feed_input(sender, Arc::clone(&source)),
        move || marks.mark_caught_up(),
        opened(Arc::clone(&source)),
    )
    .map_err(unwatched)?;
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
