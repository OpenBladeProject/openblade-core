//! The default render output as managed `WindowsThxActiveOutput.ReadDefaultOutput`
//! reads it: one read-only Core Audio observation that activates no audio
//! control interface and changes nothing.
//!
//! The multimedia and console default render endpoints must be the same
//! active device. Its friendly name and container ID are required reads, as
//! managed requires them; the THX product and endpoint properties and the
//! form factor are advisory, and a failure to read one leaves it absent.

use crate::core_audio::{
    Apartment, CONSOLE, DeviceNotifier, ENDPOINT_CHANGE, Enumerator, MULTIMEDIA, PropertyKey,
    PropertyStore, RENDER,
};
use windows_sys::Win32::Foundation::RPC_E_CHANGED_MODE;

/// `PKEY_Device_FriendlyName` (Windows SDK 10.0.26100.0
/// `functiondiscoverykeys_devpkey.h`).
const FRIENDLY_NAME: PropertyKey = PropertyKey::new(0xa45c254e_df1c_4efd_8020_67d146a850e0, 14);
/// `PKEY_Device_ContainerId`.
const CONTAINER_ID: PropertyKey = PropertyKey::new(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c, 2);
/// `PKEY_AudioEndpoint_FormFactor`.
const FORM_FACTOR: PropertyKey = PropertyKey::new(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e, 0);
/// The THX product ID property of product 736's endpoints.
const THX_PRODUCT: PropertyKey = PropertyKey::new(0x4a82dc8f_2acc_466f_b11a_3fbf40a339a0, 0);
/// The THX endpoint role property (`speakers` or `headphones`).
const THX_ENDPOINT: PropertyKey = PropertyKey::new(0x4a82dc8f_2acc_466f_b11a_3fbf40a339a0, 2);
/// `DEVICE_STATE_ACTIVE`.
const ACTIVE: u32 = 1;
/// Managed `ReadString`'s longest accepted value, in UTF-16 units.
const MAXIMUM_TEXT: usize = 1024;

/// Managed `DefaultOutput`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultRenderOutput {
    /// The endpoint ID (`IMMDevice::GetId`).
    pub id: String,
    pub name: Option<String>,
    pub container: Option<u128>,
    pub thx_product: Option<String>,
    pub thx_endpoint: Option<String>,
    pub form_factor: Option<u32>,
}

/// The current default render output, or `None` when there is none, the
/// multimedia and console defaults differ, it is not active, or any
/// required read fails.
pub fn read() -> Option<DefaultRenderOutput> {
    // A thread already in a single-threaded apartment (a loaded vendor
    // client may have entered one) can use Core Audio there; any other
    // initialization failure leaves the output unknown.
    let _apartment = match Apartment::enter() {
        Ok(apartment) => Some(apartment),
        Err(code) if code == RPC_E_CHANGED_MODE as u32 => None,
        Err(_) => return None,
    };
    observe().ok().flatten()
}

/// The reads in managed order. Every COM wrapper drops before the apartment.
fn observe() -> Result<Option<DefaultRenderOutput>, u32> {
    let enumerator = Enumerator::create()?;
    let (Some(endpoint), Some(console)) = (
        enumerator.default_endpoint(RENDER, MULTIMEDIA)?,
        enumerator.default_endpoint(RENDER, CONSOLE)?,
    ) else {
        return Ok(None);
    };
    let id = endpoint.id()?;
    // Divergent default roles are ambiguous for the vendor's default-speaker
    // contract.
    if id.is_empty() || id != console.id()? || endpoint.state()? != ACTIVE {
        return Ok(None);
    }
    let properties = endpoint.properties()?;
    let name = properties.value(&FRIENDLY_NAME)?.text(MAXIMUM_TEXT);
    let container = properties.value(&CONTAINER_ID)?.guid();
    Ok(Some(DefaultRenderOutput {
        id,
        name,
        container,
        thx_product: optional_text(&properties, &THX_PRODUCT),
        thx_endpoint: optional_text(&properties, &THX_ENDPOINT),
        form_factor: properties
            .value(&FORM_FACTOR)
            .ok()
            .and_then(|value| value.unsigned()),
    }))
}

/// Managed `ReadOptionalString`: missing advisory metadata is absent.
fn optional_text(properties: &PropertyStore, key: &PropertyKey) -> Option<String> {
    properties.value(key).ok()?.text(MAXIMUM_TEXT)
}

/// A registration of managed `WindowsThxActiveOutput.Subscribe`'s Core Audio
/// notifications on this thread. It must be dropped on the thread that made
/// it, which unregisters it before the thread leaves its apartment.
pub struct Changes {
    // Field order is drop order: unregister, release the enumerator, then
    // leave the apartment.
    _registration: Registration,
    _apartment: Option<Apartment>,
}

struct Registration {
    enumerator: Enumerator,
    notifier: DeviceNotifier,
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.enumerator.unregister(&self.notifier);
    }
}

/// Call `changed` after every endpoint state, addition, removal and property
/// change, and every render default change for the multimedia or console
/// role: whatever can change [`read`]'s answer. It runs on a Core Audio
/// thread and must not block. Fails with the `HRESULT` of the step that
/// failed.
pub fn watch(changed: impl Fn() + Send + Sync + 'static) -> Result<Changes, u32> {
    let apartment = match Apartment::enter() {
        Ok(apartment) => Some(apartment),
        Err(code) if code == RPC_E_CHANGED_MODE as u32 => None,
        Err(code) => return Err(code),
    };
    let notifier = DeviceNotifier::every(move |flow, role| {
        if (flow, role) == ENDPOINT_CHANGE || is_output_default(flow, role) {
            changed();
        }
    });
    let enumerator = Enumerator::create()?;
    enumerator.register(&notifier)?;
    Ok(Changes {
        _registration: Registration {
            enumerator,
            notifier,
        },
        _apartment: apartment,
    })
}

/// Managed `Notification.OnDefaultDeviceChanged` without `defaultMultimediaOnly`.
fn is_output_default(flow: i32, role: i32) -> bool {
    flow == RENDER && (role == MULTIMEDIA || role == CONSOLE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_render_multimedia_and_console_defaults_change_the_output() {
        assert!(is_output_default(RENDER, MULTIMEDIA));
        assert!(is_output_default(RENDER, CONSOLE));
        assert!(!is_output_default(RENDER, 2));
        assert!(!is_output_default(1, MULTIMEDIA));
        assert!(!is_output_default(1, CONSOLE));
    }

    #[test]
    fn the_every_notifier_reports_endpoint_changes_and_defaults() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&seen);
        let notifier =
            DeviceNotifier::every(move |flow, role| sink.lock().unwrap().push((flow, role)));
        // `default_changed` also raises the four endpoint notifications.
        notifier.default_changed(RENDER, CONSOLE);
        assert_eq!(
            *seen.lock().unwrap(),
            [
                (RENDER, CONSOLE),
                ENDPOINT_CHANGE,
                ENDPOINT_CHANGE,
                ENDPOINT_CHANGE,
                ENDPOINT_CHANGE
            ]
        );
    }
}
