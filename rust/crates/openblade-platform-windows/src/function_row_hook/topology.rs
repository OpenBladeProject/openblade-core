//! The default Fn layer's fresh exclusive-keyboard check: managed
//! `HasExclusiveDefaultFnLayerKeyboard` with `ClassifyTopologyKeyboard` and
//! `PlatformKeyboardDevice`, over the Raw Input device list.
//!
//! It runs on the hook thread for an edge the layer could swallow, as
//! managed's runs in its hook, so it is bounded: at most
//! [`MAXIMUM_RAW_INPUT_DEVICES`] entries into a list allocated once, one name
//! query per keyboard, and an ancestry walk of at most [`MAXIMUM_DEPTH`] nodes
//! only for a keyboard whose class is not cached. Up to [`MAXIMUM_CACHED`]
//! classes are kept by interface path and all are forgotten when the cache
//! fills, as managed's are. An unreadable name or ancestry refuses the check.
use openblade_domain::default_fn_layer::{
    catalog::{self, Profile},
    topology::{self, DeviceList, MAXIMUM_RAW_INPUT_DEVICES, Role},
};

/// Managed `PlatformKeyboardDevice.MaximumDepth`.
pub const MAXIMUM_DEPTH: usize = 16;
/// Managed `PlatformKeyboardDevice.MaximumCachedDevices`.
pub const MAXIMUM_CACHED: usize = 32;

/// One entry of `GetRawInputDeviceList`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Listed {
    pub handle: usize,
    /// `dwType` is `RIM_TYPEKEYBOARD`.
    pub keyboard: bool,
}

/// The Win32 calls the check makes, so a test can supply its own.
pub trait Supplier: Send {
    /// `GetRawInputDeviceList` with a null list: the count, or `None` when
    /// the call fails.
    fn count(&mut self) -> Option<u32>;
    /// `GetRawInputDeviceList` into `devices`: the number written, or
    /// `u32::MAX` on failure.
    fn list(&mut self, devices: &mut [Listed]) -> u32;
    /// `RIDI_DEVICENAME` of a listed device, or `None` when it cannot be read.
    fn name(&mut self, handle: usize) -> Option<String>;
    /// The device instance and its ancestors' instance IDs, nearest first,
    /// at most [`MAXIMUM_DEPTH`]; `None` when any of them cannot be read.
    fn ancestry(&mut self, instance_id: &str) -> Option<Vec<String>>;
}

/// The check of one hook run.
pub struct Topology<S> {
    supplier: S,
    devices: Vec<Listed>,
    returned: u32,
    profile: Option<&'static Profile>,
    classified: Vec<(Box<str>, bool)>,
}

impl<S: Supplier> Topology<S> {
    pub fn new(supplier: S) -> Self {
        Self {
            supplier,
            devices: vec![Listed::default(); MAXIMUM_RAW_INPUT_DEVICES as usize],
            returned: 0,
            profile: None,
            classified: Vec::with_capacity(MAXIMUM_CACHED),
        }
    }

    /// Managed `HasExclusiveBlade18Keyboard` for `profile`'s laptop keyboard.
    pub fn exclusive(&mut self, profile: &'static Profile, local_session: bool) -> bool {
        self.profile = Some(profile);
        self.returned = 0;
        topology::exclusive(local_session, self).is_ok()
    }

    /// Managed `IsPlatformDevice`, cached by path.
    fn is_platform(&mut self, path: &str) -> Option<bool> {
        if let Some((_, known)) = self.classified.iter().find(|(known, _)| **known == *path) {
            return Some(*known);
        }
        let instance = topology::instance_id(path)?.to_string();
        let ancestry = self.supplier.ancestry(&instance)?;
        let platform = topology::is_platform_ancestry(&ancestry);
        if self.classified.len() >= MAXIMUM_CACHED {
            self.classified.clear();
        }
        self.classified.push((path.into(), platform));
        Some(platform)
    }
}

impl<S: Supplier> DeviceList for Topology<S> {
    fn count(&mut self) -> Option<u32> {
        self.supplier.count()
    }

    fn list(&mut self, capacity: u32) -> u32 {
        let capacity = (capacity as usize).min(self.devices.len());
        let returned = self.supplier.list(&mut self.devices[..capacity]);
        self.returned = if returned as usize <= capacity {
            returned
        } else {
            0
        };
        returned
    }

    /// Managed `ClassifyTopologyKeyboard`.
    fn keyboard(&mut self, index: u32) -> Option<Option<Role>> {
        let listed = *self
            .devices
            .get(index as usize)
            .filter(|_| index < self.returned)?;
        if !listed.keyboard {
            return None;
        }
        if listed.handle == 0 {
            return Some(None);
        }
        let Some(name) = self.supplier.name(listed.handle) else {
            return Some(None);
        };
        if catalog::is_profile_device_path(&name, self.profile) {
            return Some(Some(Role::LaptopKeyboard));
        }
        Some(self.is_platform(&name).map(|platform| {
            if platform {
                Role::PlatformDevice
            } else {
                Role::Other
            }
        }))
    }
}

/// The Win32 supplier.
#[derive(Default)]
pub struct Win32;

impl Supplier for Win32 {
    fn count(&mut self) -> Option<u32> {
        native::count()
    }

    fn list(&mut self, devices: &mut [Listed]) -> u32 {
        native::list(devices)
    }

    fn name(&mut self, handle: usize) -> Option<String> {
        crate::reactive_input::device_path(handle).ok().flatten()
    }

    fn ancestry(&mut self, instance_id: &str) -> Option<Vec<String>> {
        native::ancestry(instance_id)
    }
}

#[allow(unsafe_code)]
mod native {
    use std::mem::size_of;

    use windows_sys::Win32::{
        Devices::DeviceAndDriverInstallation::{
            CM_Get_Device_ID_Size, CM_Get_Device_IDW, CM_Get_Parent, CM_LOCATE_DEVNODE_NORMAL,
            CM_Locate_DevNodeW, CR_SUCCESS,
        },
        UI::Input::{GetRawInputDeviceList, RAWINPUTDEVICELIST, RIM_TYPEKEYBOARD},
    };

    use super::{Listed, MAXIMUM_DEPTH};
    use openblade_domain::default_fn_layer::topology::MAXIMUM_RAW_INPUT_DEVICES;

    const ENTRY: u32 = size_of::<RAWINPUTDEVICELIST>() as u32;
    /// Managed `TryGetDeviceId`'s bound.
    const MAXIMUM_ID: u32 = 1024;

    pub(super) fn count() -> Option<u32> {
        let mut count = 0;
        // SAFETY: a null list asks for the count only.
        let result = unsafe { GetRawInputDeviceList(std::ptr::null_mut(), &mut count, ENTRY) };
        (result == 0).then_some(count)
    }

    pub(super) fn list(devices: &mut [Listed]) -> u32 {
        let mut raw = [RAWINPUTDEVICELIST {
            hDevice: std::ptr::null_mut(),
            dwType: 0,
        }; MAXIMUM_RAW_INPUT_DEVICES as usize];
        let capacity = devices.len().min(raw.len());
        let mut count = capacity as u32;
        // SAFETY: the buffer holds `count` entries of the size passed.
        let returned = unsafe { GetRawInputDeviceList(raw.as_mut_ptr(), &mut count, ENTRY) };
        if returned as usize <= capacity {
            for (target, entry) in devices.iter_mut().zip(&raw[..returned as usize]) {
                *target = Listed {
                    handle: entry.hDevice as usize,
                    keyboard: entry.dwType == RIM_TYPEKEYBOARD,
                };
            }
        }
        returned
    }

    fn device_id(node: u32) -> Option<String> {
        let mut size = 0;
        // SAFETY: the out-pointer is writable.
        if unsafe { CM_Get_Device_ID_Size(&mut size, node, 0) } != CR_SUCCESS
            || size == 0
            || size > MAXIMUM_ID
        {
            return None;
        }
        let mut buffer = vec![0_u16; size as usize + 1];
        // SAFETY: the buffer holds the length passed.
        if unsafe { CM_Get_Device_IDW(node, buffer.as_mut_ptr(), buffer.len() as u32, 0) }
            != CR_SUCCESS
        {
            return None;
        }
        let end = buffer
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(buffer.len());
        Some(String::from_utf16_lossy(&buffer[..end]))
    }

    /// Managed `ReadPlatformDevice`'s walk.
    pub(super) fn ancestry(instance_id: &str) -> Option<Vec<String>> {
        let wide: Vec<u16> = instance_id.encode_utf16().chain([0]).collect();
        let mut node = 0;
        // SAFETY: the ID is NUL-terminated and the out-pointer writable.
        if unsafe { CM_Locate_DevNodeW(&mut node, wide.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) }
            != CR_SUCCESS
        {
            return None;
        }
        let mut ancestors = Vec::new();
        for _ in 0..MAXIMUM_DEPTH {
            ancestors.push(device_id(node)?);
            let mut parent = 0;
            // SAFETY: the out-pointer is writable.
            if unsafe { CM_Get_Parent(&mut parent, node, 0) } != CR_SUCCESS {
                break;
            }
            node = parent;
        }
        Some(ancestors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openblade_domain::default_fn_layer::catalog::find;

    #[derive(Default)]
    struct Fake {
        count: Option<u32>,
        devices: Vec<(Listed, Option<&'static str>)>,
        ancestry: Option<Vec<&'static str>>,
        ancestry_reads: usize,
    }

    impl Supplier for Fake {
        fn count(&mut self) -> Option<u32> {
            self.count
        }

        fn list(&mut self, devices: &mut [Listed]) -> u32 {
            if devices.len() < self.devices.len() {
                return u32::MAX;
            }
            for (target, (listed, _)) in devices.iter_mut().zip(&self.devices) {
                *target = *listed;
            }
            self.devices.len() as u32
        }

        fn name(&mut self, handle: usize) -> Option<String> {
            self.devices
                .iter()
                .find(|(listed, _)| listed.handle == handle)
                .and_then(|(_, name)| name.map(str::to_owned))
        }

        fn ancestry(&mut self, _: &str) -> Option<Vec<String>> {
            self.ancestry_reads += 1;
            self.ancestry
                .as_ref()
                .map(|ancestry| ancestry.iter().map(|id| (*id).to_owned()).collect())
        }
    }

    const LAPTOP: &str =
        r"\\?\HID#VID_1532&PID_02B6&MI_00#7&1&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}";
    const BUTTONS: &str = r"\\?\HID#INTC816&Col01#3&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}";
    const PLATFORM: [&str; 3] = [
        r"HID\INTC816&COL01\3&0&0000",
        r"ACPI\INTC816\2&DABA3FF&0",
        r"ROOT\ACPI_HAL\0000",
    ];
    const USB: [&str; 3] = [
        r"HID\VID_046D&PID_C31C\7&0&0000",
        r"USB\VID_046D&PID_C31C\6&0&1",
        r"USB\ROOT_HUB30\5&0&0",
    ];

    fn keyboard(handle: usize, name: Option<&'static str>) -> (Listed, Option<&'static str>) {
        (
            Listed {
                handle,
                keyboard: true,
            },
            name,
        )
    }

    fn profile() -> &'static Profile {
        find(Some("RZ09-0508")).expect("catalogued")
    }

    fn check(fake: Fake) -> (bool, Topology<Fake>) {
        let mut topology = Topology::new(fake);
        let exclusive = topology.exclusive(profile(), true);
        (exclusive, topology)
    }

    #[test]
    fn laptop_alone_or_beside_platform_buttons_is_exclusive() {
        let (alone, _) = check(Fake {
            count: Some(1),
            devices: vec![keyboard(1, Some(LAPTOP))],
            ..Fake::default()
        });
        assert!(alone);
        let (buttons, mut topology) = check(Fake {
            count: Some(3),
            devices: vec![
                keyboard(1, Some(LAPTOP)),
                (
                    Listed {
                        handle: 2,
                        keyboard: false,
                    },
                    None,
                ),
                keyboard(3, Some(BUTTONS)),
            ],
            ancestry: Some(PLATFORM.to_vec()),
            ..Fake::default()
        });
        assert!(buttons);
        // The class is cached: the second check walks no ancestry.
        assert!(topology.exclusive(profile(), true));
        assert_eq!(topology.supplier.ancestry_reads, 1);
    }

    #[test]
    fn another_keyboard_remote_session_or_unreadable_identity_refuses() {
        let other = || Fake {
            count: Some(2),
            devices: vec![keyboard(1, Some(LAPTOP)), keyboard(3, Some(BUTTONS))],
            ancestry: Some(USB.to_vec()),
            ..Fake::default()
        };
        assert!(!check(other()).0);
        let mut topology = Topology::new(Fake {
            ancestry: Some(PLATFORM.to_vec()),
            ..other()
        });
        assert!(!topology.exclusive(profile(), false), "remote session");
        assert!(
            !check(Fake {
                ancestry: None,
                ..other()
            })
            .0,
            "unreadable ancestry"
        );
        assert!(
            !check(Fake {
                devices: vec![keyboard(1, Some(LAPTOP)), keyboard(3, None)],
                ..other()
            })
            .0,
            "unreadable name"
        );
        assert!(
            !check(Fake {
                devices: vec![keyboard(1, Some(LAPTOP)), keyboard(0, Some(BUTTONS))],
                ..other()
            })
            .0,
            "null handle"
        );
    }

    #[test]
    fn failed_or_unbounded_lists_and_a_missing_laptop_refuse() {
        let laptop = || vec![keyboard(1, Some(LAPTOP))];
        for count in [None, Some(0), Some(MAXIMUM_RAW_INPUT_DEVICES + 1)] {
            assert!(
                !check(Fake {
                    count,
                    devices: laptop(),
                    ..Fake::default()
                })
                .0
            );
        }
        // The list grew between the two calls.
        assert!(
            !check(Fake {
                count: Some(1),
                devices: vec![keyboard(1, Some(LAPTOP)), keyboard(2, Some(LAPTOP))],
                ..Fake::default()
            })
            .0
        );
        // Another model's laptop keyboard is not this profile's.
        let other_model =
            r"\\?\HID#VID_1532&PID_02E0&MI_00#7&1&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}";
        assert!(
            !check(Fake {
                count: Some(1),
                devices: vec![keyboard(1, Some(other_model))],
                ancestry: Some(USB.to_vec()),
                ..Fake::default()
            })
            .0
        );
    }

    #[test]
    fn a_full_cache_forgets_every_class() {
        let mut topology = Topology::new(Fake {
            ancestry: Some(PLATFORM.to_vec()),
            ..Fake::default()
        });
        for index in 0..MAXIMUM_CACHED {
            let path = format!(r"\\?\HID#INTC816&Col{index:02}#3&0&0000#{{guid}}");
            assert_eq!(topology.is_platform(&path), Some(true));
        }
        assert_eq!(topology.classified.len(), MAXIMUM_CACHED);
        assert_eq!(topology.is_platform(BUTTONS), Some(true));
        assert_eq!(topology.classified.len(), 1);
    }
}
