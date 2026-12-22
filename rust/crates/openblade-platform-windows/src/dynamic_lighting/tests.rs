//! The enumeration rules over scripted interfaces, and the setting's types.
//! No test enumerates a device or reads the registry.
use windows_sys::Win32::{
    Devices::Properties::DEVPROP_TYPE_UINT32,
    Foundation::{ERROR_ACCESS_DENIED, ERROR_NOT_FOUND},
    System::Registry::{REG_BINARY, REG_QWORD, REG_SZ},
};

use super::*;

/// One scripted interface: whether it is active, and its properties in the
/// order `Property` names them.
#[derive(Clone)]
struct Scripted {
    active: bool,
    properties: [Result<Raw, u32>; 4],
}

const fn uint16(value: u16) -> Result<Raw, u32> {
    Ok(Raw {
        kind: DEVPROP_TYPE_UINT16,
        size: 2,
        value,
    })
}

fn array(vendor: u16, product: u16) -> Scripted {
    Scripted {
        active: true,
        properties: [uint16(0x59), uint16(1), uint16(vendor), uint16(product)],
    }
}

struct Script {
    interfaces: Vec<Scripted>,
    /// Ends the enumeration with this error instead of a clean end.
    end: Option<u32>,
    selected: usize,
}

impl Interfaces for Script {
    fn select(&mut self, index: u32) -> io::Result<Option<bool>> {
        self.selected = index as usize;
        match (self.interfaces.get(self.selected), self.end) {
            (Some(interface), _) => Ok(Some(interface.active)),
            (None, None) => Ok(None),
            (None, Some(error)) => Err(io::Error::from_raw_os_error(error as i32)),
        }
    }

    fn read(&mut self, property: Property) -> io::Result<Raw> {
        let interface = &self.interfaces[self.selected];
        assert!(interface.active, "an inactive interface is never read");
        interface.properties[property as usize]
            .map_err(|error| io::Error::from_raw_os_error(error as i32))
    }
}

fn run(interfaces: &[Scripted], end: Option<u32>) -> io::Result<Vec<Endpoint>> {
    observe(&mut Script {
        interfaces: interfaces.to_vec(),
        end,
        selected: 0,
    })
}

const fn endpoint(vendor: u16, product: u16) -> Endpoint {
    Endpoint {
        vendor_id: Some(vendor),
        product_id: Some(product),
    }
}

#[test]
fn only_active_lamp_array_interfaces_are_endpoints() {
    let mut keyboard = array(0x1532, 0x02C6);
    keyboard.properties[0] = uint16(0x01);
    keyboard.properties[1] = uint16(0x06);
    let mut other_usage = array(0x1532, 0x02C6);
    other_usage.properties[1] = uint16(0x02);
    let mut other_page = array(0x1532, 0x02C6);
    other_page.properties[0] = uint16(0x0C);
    let mut inactive = array(0x1532, 0x02C6);
    inactive.active = false;
    assert_eq!(
        run(
            &[
                keyboard,
                inactive,
                array(0x046D, 0xC547),
                other_usage,
                other_page,
                array(0x1532, 0x02C6),
            ],
            None
        )
        .unwrap(),
        [endpoint(0x046D, 0xC547), endpoint(0x1532, 0x02C6)]
    );
    assert_eq!(run(&[], None).unwrap(), []);
}

#[test]
fn an_unreadable_usage_fails_the_observation() {
    for position in [0, 1] {
        let mut interface = array(0x1532, 0x02C6);
        interface.properties[position] = Err(ERROR_NOT_FOUND);
        assert_eq!(
            run(&[interface], None).unwrap_err().raw_os_error(),
            Some(ERROR_NOT_FOUND as i32),
            "{position}"
        );
        for raw in [
            Raw {
                kind: DEVPROP_TYPE_UINT32,
                size: 2,
                value: 1,
            },
            Raw {
                kind: DEVPROP_TYPE_UINT16,
                size: 1,
                value: 1,
            },
        ] {
            let mut interface = array(0x1532, 0x02C6);
            interface.properties[position] = Ok(raw);
            assert_eq!(
                run(&[interface], None).unwrap_err().kind(),
                io::ErrorKind::InvalidData,
                "{raw:?}"
            );
        }
    }
}

#[test]
fn an_unreadable_identity_leaves_the_array_unidentified() {
    let mut no_vendor = array(0x1532, 0x02C6);
    no_vendor.properties[2] = Err(ERROR_NOT_FOUND);
    let mut odd_product = array(0x1532, 0x02C6);
    odd_product.properties[3] = Ok(Raw {
        kind: DEVPROP_TYPE_UINT32,
        size: 4,
        value: 0x02C6,
    });
    assert_eq!(
        run(&[no_vendor, odd_product], None).unwrap(),
        [
            Endpoint {
                vendor_id: None,
                product_id: Some(0x02C6)
            },
            Endpoint {
                vendor_id: Some(0x1532),
                product_id: None
            }
        ]
    );
}

#[test]
fn an_enumeration_that_fails_or_never_ends_is_an_error() {
    let error = run(&[array(0x1532, 0x02C6)], Some(ERROR_ACCESS_DENIED)).unwrap_err();
    assert_eq!(error.raw_os_error(), Some(ERROR_ACCESS_DENIED as i32));

    let endless = vec![array(0x1532, 0x02C6); MAXIMUM_INTERFACES as usize];
    assert_eq!(
        run(&endless, None).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}

#[test]
fn the_setting_is_the_default_a_dword_or_an_error() {
    for missing in [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND] {
        assert_eq!(
            decode_setting(missing, 0, 0, 0).unwrap(),
            UserSetting::NotConfigured
        );
    }
    for (value, setting) in [
        (0, UserSetting::Disabled),
        (1, UserSetting::Enabled),
        (2, UserSetting::Enabled),
        (u32::MAX, UserSetting::Enabled),
    ] {
        assert_eq!(
            decode_setting(ERROR_SUCCESS, REG_DWORD, 4, value).unwrap(),
            setting
        );
    }
    for (status, kind, size) in [
        (ERROR_SUCCESS, REG_SZ, 2),
        (ERROR_SUCCESS, REG_BINARY, 4),
        (ERROR_SUCCESS, REG_DWORD, 2),
        (ERROR_MORE_DATA, REG_QWORD, 8),
    ] {
        assert_eq!(
            decode_setting(status, kind, size, 0).unwrap_err().kind(),
            io::ErrorKind::InvalidData,
            "{status} {kind} {size}"
        );
    }
    assert_eq!(
        decode_setting(ERROR_ACCESS_DENIED, 0, 0, 0)
            .unwrap_err()
            .raw_os_error(),
        Some(ERROR_ACCESS_DENIED as i32)
    );
}
