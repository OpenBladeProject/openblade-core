//! The Windows source of the key-triggered role: the platform crate's
//! observe-only keyboard Raw Input sink, with the domain's device-name
//! classification. The sink names the keyboards of the supported models and
//! hands the role nothing from any other device.
use openblade_domain::reactive_key_map::KeyboardModel;
use openblade_platform_windows::reactive_input::{Event, Watch, watch_keyboards};

/// Start the sink. `publish` runs on the sink's thread and must not block;
/// `opened` reports the setup, as the platform's `watch_keyboards`.
pub(super) fn start(
    publish: Box<dyn Fn(Event<KeyboardModel>) + Send>,
    opened: Box<dyn FnOnce(Result<(), u32>) + Send>,
) -> Result<Watch, u32> {
    watch_keyboards(KeyboardModel::from_device_path, publish, opened)
}
