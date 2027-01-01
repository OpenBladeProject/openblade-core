use super::{
    Action, Key, Shortcut, allows_function_row,
    catalog::{self, PROFILES, Shortcuts},
    fn_source::{Device, FnSource, Observed},
    keyboard::Keyboard,
    pass_through_shortcut, profile_assigns,
    topology::{self, DeviceList, Role, Unavailable},
};
use crate::function_row::Phase;

const P: Key = Key::new(0x19, false);
const F2: Key = Key::new(0x3C, false);
const UP: Key = Key::new(0x48, true);

#[test]
fn every_profile_is_exact_and_unique() {
    for (index, profile) in PROFILES.iter().enumerate() {
        // Only a number that two laptops share names no profile.
        let shared = profile.model_number == "RZ09-0238";
        assert_eq!(
            catalog::find(Some(profile.model_number)),
            (!shared).then_some(profile)
        );
        assert_eq!(
            catalog::find_by_usb_product_id(profile.usb_product_id),
            Some(profile)
        );
        let product = u16::from_str_radix(profile.usb_product_id, 16).unwrap();
        assert_eq!(catalog::find_by_usb_product(product), Some(profile));
        assert!(
            PROFILES[..index]
                .iter()
                .all(|other| other.usb_product_id != profile.usb_product_id
                    && (shared || other.model_number != profile.model_number))
        );
    }
    // The longest number wins over the shorter one it begins with.
    for (sku, model) in [
        ("rz09-03135E92", Some("RZ09-03135")),
        ("RZ09-03138E92", Some("RZ09-0313")),
        ("RZ09-03102E11", Some("RZ09-03102")),
        ("RZ09-03100E11", Some("RZ09-0310")),
        ("RZ09-02385E92", None),
    ] {
        let found = catalog::find(Some(sku)).map(|profile| profile.model_number);
        assert_eq!(found, model, "{sku}");
    }
    assert_eq!(catalog::find(Some("RZ09-0999")), None);
    assert_eq!(catalog::find(Some("  ")), None);
    assert_eq!(catalog::find(None), None);
    let driver_mode: [&str; 2] = ["RZ09-0528", "RZ09-0581"];
    for profile in &PROFILES {
        assert_eq!(
            profile.driver_mode_owns_function_row,
            driver_mode.contains(&profile.model_number)
        );
    }
}

#[test]
fn only_the_exact_product_is_the_profile_device() {
    let profile = catalog::find(Some("RZ09-0484"));
    let path =
        r"\\?\HID#VID_1532&PID_02A0&MI_01&Col04#7&1&0003#{4d1e55b2-f16f-11cf-88cb-001111000030}";
    assert!(catalog::is_profile_device_path(path, profile));
    assert!(!catalog::is_profile_device_path(
        r"\\?\HID#VID_1532&PID_02E0&MI_01&Col04#7&1&0003#{4d1e55b2-f16f-11cf-88cb-001111000030}",
        profile
    ));
    assert!(!catalog::is_profile_device_path(path, None));
    assert_eq!(
        catalog::read_razer_product_id("vid_1532&pid_02e0").map(|id| id.as_str() == "02E0"),
        Some(true)
    );
    assert_eq!(catalog::read_razer_product_id("VID_1532&PID_02E"), None);
    assert_eq!(catalog::read_razer_product_id("VID_1532&PID_02E0X"), None);
    assert_eq!(
        catalog::read_razer_product_id("VID_1532&PID_02E0#VID_1532&PID_02E0"),
        None
    );
}

#[test]
fn assignments_follow_the_profile() {
    let legacy = catalog::find(Some("RZ09-0287"));
    let driver = catalog::find(Some("RZ09-0581"));
    assert!(profile_assigns(legacy, F2));
    assert!(!profile_assigns(legacy, P));
    assert!(!profile_assigns(driver, F2));
    assert!(profile_assigns(driver, P));
    assert!(profile_assigns(driver, UP));
    // An unmapped key has no default action to refuse.
    assert!(profile_assigns(legacy, Key::new(0x1E, false)));
    assert!(!profile_assigns(None, Key::new(0x1E, false)));
    assert!(allows_function_row(0x3C, true));
    assert!(!allows_function_row(0x3C, false));
    assert!(allows_function_row(0x19, false));
    assert_eq!(
        pass_through_shortcut(Action::Performance, driver, true, true),
        Some(Shortcut::Performance)
    );
    assert_eq!(
        pass_through_shortcut(Action::Performance, legacy, true, true),
        None
    );
    assert_eq!(
        pass_through_shortcut(Action::VolumeDown, driver, true, true),
        None
    );
    assert!(catalog::find(Some("RZ09-0529")).is_some_and(|profile| {
        !profile.allows(Shortcuts::INSERT) && profile.allows(Shortcuts::PERFORMANCE)
    }));
}

#[test]
fn a_second_collection_is_ambiguous_until_reset() {
    let profile = catalog::find(Some("RZ09-0421"));
    let device = Device::classify(profile, Some("028A"));
    let mut source = FnSource::default();
    assert_eq!(
        source.observe(device, 7, &[4, 0x0A, 0], true),
        Observed::Pressed
    );
    assert!(source.function_held());
    assert_eq!(source.observe(device, 8, &[4, 0, 0], true), Observed::None);
    assert!(source.is_ambiguous() && !source.function_held());
    assert_eq!(source.read(), None);
    assert_eq!(
        source.observe(device, 7, &[4, 0x0B, 0], true),
        Observed::None
    );
    source.reset();
    assert_eq!(
        source.observe(device, 8, &[4, 0, 0], true),
        Observed::FirstReleased
    );
    assert_eq!(source.read(), Some(false));
    // An unadmitted or another model's keyboard leaves Fn unknown.
    assert_eq!(
        source.observe(Device::classify(profile, Some("02E0")), 8, &[4, 0x0A], true),
        Observed::None
    );
    assert_eq!(source.read(), None);
}

#[test]
fn a_swallowed_press_stays_latched_until_its_release() {
    let mut keyboard = Keyboard::default();
    let (suppress, down) = keyboard.process(F2, true, false, true, true);
    assert!(suppress);
    assert_eq!(down.map(|event| event.phase), Some(Phase::Down));
    // A swallowed press's repeat looks fresh and still repeats.
    let (suppress, repeat) = keyboard.process(F2, true, false, false, false);
    assert!(suppress);
    assert_eq!(repeat.map(|event| event.phase), Some(Phase::Repeat));
    assert!(keyboard.has_active_function_row_keys());
    keyboard.cancel();
    let (suppress, up) = keyboard.process(F2, false, false, false, false);
    assert!(suppress && up.is_none());
    assert!(!keyboard.has_active_function_row_keys());
}

#[test]
fn topology_loss_passes_the_rest_of_every_press() {
    let mut keyboard = Keyboard::default();
    let decision = keyboard.process_exclusive(P, true, false, true, true, || true);
    assert!(decision.suppress && !decision.topology_lost);
    let decision = keyboard.process_exclusive(P, false, false, true, true, || false);
    assert!(decision.topology_lost && !decision.suppress && decision.event.is_none());
    // A press that never needs the check never asks for it.
    let decision = keyboard.process_exclusive(P, true, false, false, true, || panic!("asked"));
    assert!(!decision.suppress);
    assert_eq!(keyboard.take_fresh_pass_through(P), None);
}

#[test]
fn a_missed_edge_latches_pass_through_and_owes_the_release() {
    let mut keyboard = Keyboard::default();
    assert!(keyboard.process(UP, true, false, true, true).0);
    let reconciled = keyboard.reconcile_missed_edge(UP, false, false);
    assert!(reconciled.reconciled && reconciled.reinstall);
    assert_eq!(reconciled.release.map(|event| event.phase), Some(Phase::Up));
    // An F-row key the Windows hook does not own only drains tracked presses.
    assert_eq!(
        keyboard.reconcile_missed_edge(F2, true, false),
        Default::default()
    );
}

struct Script<'a> {
    count: Option<u32>,
    returned: u32,
    keyboards: &'a [Option<Option<Role>>],
}

impl DeviceList for Script<'_> {
    fn count(&mut self) -> Option<u32> {
        self.count
    }
    fn list(&mut self, _: u32) -> u32 {
        self.returned
    }
    fn keyboard(&mut self, index: u32) -> Option<Option<Role>> {
        self.keyboards[index as usize]
    }
}

#[test]
fn only_the_laptop_and_platform_buttons_are_exclusive() {
    let check = |local, count, returned, keyboards: &[Option<Option<Role>>]| {
        topology::exclusive(
            local,
            &mut Script {
                count,
                returned,
                keyboards,
            },
        )
    };
    let laptop = Some(Some(Role::LaptopKeyboard));
    let platform = Some(Some(Role::PlatformDevice));
    assert_eq!(check(true, Some(3), 3, &[None, platform, laptop]), Ok(()));
    assert_eq!(
        check(false, Some(1), 1, &[laptop]),
        Err(Unavailable::RemoteSession)
    );
    assert_eq!(check(true, Some(0), 0, &[]), Err(Unavailable::Count));
    assert_eq!(
        check(true, Some(129), 1, &[laptop]),
        Err(Unavailable::Count)
    );
    assert_eq!(check(true, None, 1, &[laptop]), Err(Unavailable::Count));
    assert_eq!(check(true, Some(1), u32::MAX, &[]), Err(Unavailable::List));
    assert_eq!(
        check(true, Some(2), 2, &[laptop, Some(None)]),
        Err(Unavailable::UnverifiedKeyboard)
    );
    assert_eq!(
        check(true, Some(2), 2, &[laptop, Some(Some(Role::Other))]),
        Err(Unavailable::AnotherKeyboard)
    );
    assert_eq!(
        check(true, Some(1), 1, &[platform]),
        Err(Unavailable::NoLaptopKeyboard)
    );
}

#[test]
fn platform_ancestry_needs_an_acpi_transport() {
    let id = topology::instance_id(
        r"\\?\HID#INTC816&Col01#3&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}",
    )
    .expect("instance id");
    let mut text = [0u8; 64];
    let mut length = 0;
    for c in id.chars() {
        text[length] = c as u8;
        length += 1;
    }
    assert_eq!(&text[..length], br"HID\INTC816&Col01\3&0&0000");
    assert_eq!(topology::instance_id(r"HID#A#B#{x}"), None);
    assert!(topology::is_platform_ancestry(&[
        r"HID\INTC816&COL01\3&0&0000",
        r"ButtonConverter\ConvertedDevice\1",
        r"ACPI\INTC816\2&daba3ff&0",
    ]));
    assert!(!topology::is_platform_ancestry(&[
        r"HID\VID_1532&PID_02E0&MI_00\8&1&0000",
        r"USB\VID_1532&PID_02E0&MI_00\7&1&0000",
        r"ACPI\PNP0A08\0",
    ]));
    assert!(!topology::is_platform_ancestry(&[r"HID\INTC816\1"]));
}
