//! Managed `RazerDisplayBrightnessDriverStack`
//! (src/OpenBlade.Service/WindowsRazerDisplayBrightnessHidTransport.cs:8-44):
//! one row per exact model, and what managed's device search admits against a
//! row (`IsExactControlDevice`, the per-device half of
//! `ValidateVirtualConsumerDevice`).
//!
//! Every identity of a row comes from its one product ID and virtual consumer
//! service, and its members are private: a search asks one row's questions
//! and cannot put one model's control interface beside another's consumer.

use openblade_domain::ordinal_case::{
    same_ordinal_ignoring_case, starts_with_ordinal_ignoring_case,
};

use super::hid::{Search, WriteResult};
use crate::driver_trust::package::Package;

/// Managed `ControlServiceName`, and its spelling of the control package's
/// hardware ID. Both are the same on every model.
const CONTROL_SERVICE: &str = "RzCommon";
const CONTROL_HARDWARE_ID: &str = r"RAZER\DeviceContol";

/// One model's driver tuple.
#[derive(Debug)]
pub(crate) struct Stack {
    model: &'static str,
    control_prefix: &'static str,
    control_ancestor: &'static str,
    consumer_prefix: &'static str,
    consumer_ancestor: &'static str,
    consumer_service: &'static str,
    consumer_hardware_id: &'static str,
}

macro_rules! stack {
    ($model:literal, $product:literal, $service:literal) => {
        Stack {
            model: $model,
            control_prefix: concat!(r"RZCONTROL\VID_1532&PID_", $product, r"&MI_00\"),
            control_ancestor: concat!(r"USB\VID_1532&PID_", $product, r"&MI_02\"),
            consumer_prefix: concat!(r"RZVIRTUAL\VID_1532&PID_", $product, r"&MI_00&COL03\"),
            consumer_ancestor: concat!(r"USB\VID_1532&PID_", $product, r"&MI_01\"),
            consumer_service: $service,
            consumer_hardware_id: concat!(r"RZVIRTUAL\VID_1532&PID_", $product, "&MI_00&COL03"),
        }
    };
}

/// Managed `Rz09_0581Stack`.
pub(crate) const RZ09_0581: Stack = stack!("RZ09-0581", "02E0", "RzDev_02e0");

/// Managed `Rz09_0528Stack`. The native Service does not serve RZ09-0528, so
/// the row exists in test builds only: a product build that names it does not
/// compile. The stage that serves the model removes the gate.
#[cfg(test)]
pub(crate) const RZ09_0528: Stack = stack!("RZ09-0528", "02C6", "RzDev_02c6");

impl Stack {
    /// The exact model the row belongs to.
    pub(crate) fn model(&self) -> &'static str {
        self.model
    }

    /// Managed `IsExactControlInstance`.
    pub(crate) fn is_control_instance(&self, instance: &str) -> bool {
        starts_with_ordinal_ignoring_case(instance, self.control_prefix)
    }

    /// Managed `IsExactControlDevice` for the device `instance`: Ok(true)
    /// admits it, Err carries the identity failure, Ok(false) is another
    /// device. Each read runs only once the ones before it have passed:
    /// `service` is the device's, `has_ancestor` walks to a prefix, and
    /// `package` captures a service's installed package by hardware ID.
    pub(crate) fn control(
        &self,
        instance: &str,
        service: impl FnOnce() -> Result<String, String>,
        has_ancestor: impl FnOnce(&str) -> Result<bool, String>,
        package: impl FnOnce(&str, &str) -> Package,
    ) -> Result<bool, String> {
        if !self.is_control_instance(instance) {
            return Ok(false);
        }
        let service = service()?;
        if !same_ordinal_ignoring_case(&service, CONTROL_SERVICE) {
            return Err(format!(
                "The exact Razer control device uses unexpected service '{service}'."
            ));
        }
        if !has_ancestor(self.control_ancestor)? {
            return Err(
                "The Razer control interface has no admitted physical-device ancestor.".into(),
            );
        }
        let package = package(CONTROL_SERVICE, CONTROL_HARDWARE_ID);
        if package.trusted() {
            return Ok(true);
        }
        Err(package
            .failure()
            .unwrap_or("The Razer control driver installed package is missing or not trusted.")
            .to_owned())
    }

    /// One device of managed `ValidateVirtualConsumerDevice`'s enumeration:
    /// the verdict once the exact device reaches its package, else None with
    /// `search` told what was seen. The reads are as `control`'s. An
    /// untrusted package is Unavailable, as managed reports it.
    pub(crate) fn consumer(
        &self,
        search: &mut Search,
        instance: &str,
        service: impl FnOnce() -> Result<String, String>,
        has_ancestor: impl FnOnce(&str) -> Result<bool, String>,
        package: impl FnOnce(&str, &str) -> Package,
    ) -> Option<WriteResult> {
        if !starts_with_ordinal_ignoring_case(instance, self.consumer_prefix) {
            return None;
        }
        search.exact_seen(None);
        let service = match service() {
            Ok(service) => service,
            Err(error) => {
                search.inspection_failed(error);
                return None;
            }
        };
        // As managed: the ancestor is walked only for the exact service.
        if !same_ordinal_ignoring_case(&service, self.consumer_service) {
            return None;
        }
        match has_ancestor(self.consumer_ancestor) {
            Ok(true) => {}
            Ok(false) => return None,
            Err(error) => {
                search.inspection_failed(error);
                return None;
            }
        }
        let package = package(self.consumer_service, self.consumer_hardware_id);
        Some(if package.trusted() {
            WriteResult::applied()
        } else {
            WriteResult::unavailable(Some(
                package
                    .failure()
                    .unwrap_or(
                        "The Razer Consumer Control driver installed package is missing or not trusted.",
                    )
                    .to_owned(),
            ))
        })
    }
}

#[cfg(test)]
#[path = "display_brightness_stack_tests.rs"]
mod tests;
