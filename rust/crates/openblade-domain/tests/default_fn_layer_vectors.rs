//! The managed vectors for the shared default Fn layer.
//!
//! `DefaultFnLayerNativeVectorTests` records every row from the real managed
//! classes: the catalog, the report and path decoders, the platform ancestry,
//! the topology check, `SynapseFnLayerInputState` and
//! `Blade18DefaultFnInputState` through the hook and Raw Input helpers that
//! gate it. Here the domain replays each row and must match managed exactly.
use openblade_domain::{
    default_fn_layer::{
        ACTION_COUNT, Action, Key, allows_function_row,
        catalog::{self, PROFILES},
        fn_source::{Device, FnSource, Observed},
        keyboard::{Event, Keyboard},
        pass_through_shortcut, profile_assigns,
        topology::{self, DeviceList, Role, Unavailable},
    },
    function_row::Phase,
};
use serde_json::{Value, json};

const VECTORS: &str = include_str!(
    "../../../../tools/openblade-windows-host/tests/data/default-fn-layer-vectors.json"
);

fn root() -> Value {
    serde_json::from_str(VECTORS).expect("vectors parse")
}

fn rows<'a>(root: &'a Value, member: &str) -> &'a Vec<Value> {
    root[member].as_array().expect(member)
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).expect("hex byte"))
        .collect()
}

/// The profile of a row, which names it by USB product: two products share the
/// number RZ09-0238.
fn profile(row: &Value) -> Option<&'static catalog::Profile> {
    row["usbProductId"]
        .as_str()
        .map(|product| catalog::find_by_usb_product_id(product).expect("profiled USB product"))
}

#[test]
fn the_catalog_is_managed_s() {
    let root = root();
    let profiles = rows(&root, "profiles");
    assert_eq!(profiles.len(), PROFILES.len());
    for (row, profile) in profiles.iter().zip(&PROFILES) {
        assert_eq!(row["usbProductId"], profile.usb_product_id);
        assert_eq!(
            row["expect"],
            json!({
                "model": profile.model_number,
                "synapseProductId": profile.synapse_product_id,
                "shortcuts": profile.shortcuts.bits(),
                "reportLength": profile.report_length,
                "driverModeOwnsFunctionRow": profile.driver_mode_owns_function_row,
            }),
            "{}",
            profile.model_number
        );
    }
    for row in rows(&root, "find") {
        let found = catalog::find(row["input"].as_str()).map(|profile| profile.model_number);
        assert_eq!(json!(found), row["expect"], "find {}", row["input"]);
    }
    for row in rows(&root, "findByProductId") {
        let found = row["input"]
            .as_str()
            .and_then(catalog::find_by_usb_product_id)
            .map(|profile| profile.model_number);
        assert_eq!(json!(found), row["expect"], "by product {}", row["input"]);
    }
}

#[test]
fn every_profile_assigns_what_managed_assigns() {
    let root = root();
    let keys: Vec<Key> = rows(&root, "keys")
        .iter()
        .map(|key| {
            Key::new(
                key[0].as_u64().expect("scan") as u16,
                key[1].as_bool().expect("extended"),
            )
        })
        .collect();
    for row in rows(&root, "assigns") {
        let profile = profile(row);
        let assigns: Vec<bool> = keys
            .iter()
            .map(|&key| profile_assigns(profile, key))
            .collect();
        assert_eq!(json!(assigns), row["expect"], "{}", row["usbProductId"]);
    }
    for row in rows(&root, "allowsFunctionRow") {
        let scan = row["scan"].as_u64().expect("scan") as u16;
        let windows_hook = row["backend"] == "WindowsHook";
        assert_eq!(
            json!(allows_function_row(scan, windows_hook)),
            row["expect"],
            "{row}"
        );
    }
    // The recorded keys open with one per action, in managed action order.
    let actions: Vec<Action> = keys[..ACTION_COUNT]
        .iter()
        .map(|key| key.action().expect("mapped key"))
        .collect();
    for row in rows(&root, "passThrough") {
        let profile = profile(row);
        let shortcuts: Vec<Option<String>> = actions
            .iter()
            .flat_map(|&action| {
                [(true, true), (true, false), (false, true)].map(|(admitted, held)| {
                    pass_through_shortcut(action, profile, admitted, held)
                        .map(|shortcut| format!("{shortcut:?}"))
                })
            })
            .collect();
        assert_eq!(json!(shortcuts), row["expect"], "{}", row["usbProductId"]);
    }
    for row in rows(&root, "functionHeld") {
        let report = hex(row["report"].as_str().expect("report"));
        assert_eq!(
            json!(catalog::is_function_held(&report)),
            row["expect"],
            "{row}"
        );
    }
}

#[test]
fn paths_and_ancestries_parse_as_managed_parses_them() {
    let root = root();
    for row in rows(&root, "paths") {
        let input = row["input"].as_str().expect("input");
        let product = catalog::read_razer_product_id(input);
        assert_eq!(
            json!(product.as_ref().map(catalog::ProductId::as_str)),
            row["productId"],
            "{input}"
        );
        let profiles: Vec<bool> = ["RZ09-0581", "RZ09-0484", "RZ09-0287"]
            .iter()
            .map(|model| catalog::is_profile_device_path(input, catalog::find(Some(model))))
            .collect();
        assert_eq!(json!(profiles), row["profilePaths"], "{input}");
        assert_eq!(
            json!(topology::instance_id(input).map(|id| id.to_string())),
            row["instanceId"],
            "{input}"
        );
    }
    for row in rows(&root, "ancestries") {
        let ancestors: Vec<&str> = row["input"]
            .as_array()
            .expect("ancestors")
            .iter()
            .map(|id| id.as_str().expect("id"))
            .collect();
        assert_eq!(
            json!(topology::is_platform_ancestry(&ancestors)),
            row["expect"],
            "{ancestors:?}"
        );
    }
}

struct Script<'a> {
    row: &'a Value,
    classified: u64,
}

impl DeviceList for Script<'_> {
    fn count(&mut self) -> Option<u32> {
        (self.row["countReturn"] == 0).then(|| self.row["count"].as_u64().expect("count") as u32)
    }

    fn list(&mut self, capacity: u32) -> u32 {
        assert_eq!(
            u64::from(capacity),
            self.row["count"].as_u64().expect("count")
        );
        self.row["listReturn"].as_u64().expect("list") as u32
    }

    fn keyboard(&mut self, index: u32) -> Option<Option<Role>> {
        let entry = &self.row["entries"][index as usize];
        if entry[0] != 1 {
            return None;
        }
        if entry[1] == 0 {
            return Some(None);
        }
        self.classified += 1;
        Some(match entry[2].as_str() {
            Some("laptop") => Some(Role::LaptopKeyboard),
            Some("platform") => Some(Role::PlatformDevice),
            Some("other") => Some(Role::Other),
            _ => None,
        })
    }
}

#[test]
fn the_topology_check_refuses_as_managed_refuses() {
    let root = root();
    for row in rows(&root, "topology") {
        let mut script = Script { row, classified: 0 };
        let result = topology::exclusive(row["local"].as_bool().expect("local"), &mut script);
        let name = match result {
            Ok(()) => "Exclusive",
            Err(Unavailable::RemoteSession) => "RemoteSession",
            Err(Unavailable::Count) => "Count",
            Err(Unavailable::List) => "List",
            Err(Unavailable::UnverifiedKeyboard) => "UnverifiedKeyboard",
            Err(Unavailable::AnotherKeyboard) => "AnotherKeyboard",
            Err(Unavailable::NoLaptopKeyboard) => "NoLaptopKeyboard",
        };
        assert_eq!(
            json!({ "result": name, "classified": script.classified }),
            row["expect"],
            "{}",
            row["name"]
        );
    }
}

fn observed(observed: Observed) -> &'static str {
    match observed {
        Observed::None => "None",
        Observed::FirstReleased => "FirstReleased",
        Observed::Pressed => "Pressed",
        Observed::Released => "Released",
    }
}

#[test]
fn the_fn_source_binds_and_invalidates_as_managed() {
    let root = root();
    for row in rows(&root, "fnSource") {
        let verified = profile(row);
        let mut source = FnSource::default();
        let mut states = Vec::new();
        for step in row["steps"].as_array().expect("steps") {
            let step: Vec<&str> = step.as_str().expect("step").split(' ').collect();
            let mut outcome = "-";
            match step[0] {
                "reset" => source.reset(),
                "invalidate" => source.invalidate(),
                "forget" => source.invalidate_knowledge(),
                "o" => {
                    let product = match step[1] {
                        "own" => Some(verified.map_or("02A0", |profile| profile.usb_product_id)),
                        "other" => Some(
                            if verified.map(|profile| profile.usb_product_id) == Some("0234") {
                                "02E0"
                            } else {
                                "0234"
                            },
                        ),
                        _ => None,
                    };
                    let report = if step[3] == "-" {
                        Vec::new()
                    } else {
                        hex(step[3])
                    };
                    outcome = observed(source.observe(
                        Device::classify(verified, product),
                        step[2].parse().expect("collection"),
                        &report,
                        step[4] == "1",
                    ));
                }
                other => panic!("unknown step {other}"),
            }
            states.push(json!([
                outcome,
                source.function_held(),
                source.is_ambiguous(),
                source.read(),
                source.is_bound_collection(1),
                source.is_bound_collection(2),
            ]));
        }
        assert_eq!(json!(states), row["expect"], "{}", row["name"]);
    }
}

fn event(event: Option<Event>) -> Value {
    event.map_or(Value::Null, |event| {
        let phase = match event.phase {
            Phase::Down => "Down",
            Phase::Repeat => "Repeat",
            Phase::Up => "Up",
        };
        json!(format!("{:?}:{phase}", event.action))
    })
}

#[test]
fn the_hook_latch_matches_managed() {
    let root = root();
    for row in rows(&root, "keyboard") {
        let mut keyboard = Keyboard::default();
        let mut results = Vec::new();
        for step in row["steps"].as_array().expect("steps") {
            let step: Vec<&str> = step.as_str().expect("step").split(' ').collect();
            let flag = |index: usize| step[index] == "1";
            let key = || Key::new(u16::from_str_radix(step[1], 16).expect("scan"), flag(2));
            let result = match step[0] {
                "h" => {
                    let mut asked = false;
                    let decision = keyboard.process_exclusive(
                        key(),
                        flag(3),
                        flag(4),
                        flag(5),
                        flag(6),
                        || {
                            asked = true;
                            flag(7)
                        },
                    );
                    json!([
                        decision.suppress,
                        event(decision.event),
                        asked,
                        decision.topology_lost
                    ])
                }
                "f" => json!(
                    keyboard
                        .take_fresh_pass_through(key())
                        .map(|action| format!("{action:?}"))
                ),
                "r" => {
                    let reconciled =
                        keyboard.reconcile_missed_edge(key(), flag(3), step[4] == "WindowsHook");
                    json!([
                        reconciled.reconciled,
                        event(reconciled.release),
                        reconciled.reinstall
                    ])
                }
                "c" => {
                    keyboard.cancel_press(key());
                    Value::Null
                }
                "cancel" => {
                    keyboard.cancel();
                    Value::Null
                }
                "passAll" => {
                    keyboard.pass_through_all_presses();
                    Value::Null
                }
                other => panic!("unknown step {other}"),
            };
            results.push(json!([result, keyboard.has_active_function_row_keys()]));
        }
        assert_eq!(json!(results), row["expect"], "{}", row["name"]);
    }
}

/// The guide's product count and its per-product table name exactly the
/// catalog's profiles.
#[test]
fn the_guide_lists_the_catalog() {
    let guide = include_str!("../../../../docs/synapse-default-fn-layer.md");
    let count = format!("Each of the {} admitted products:", PROFILES.len());
    assert!(guide.contains(&count), "{count}");
    let mut listed = 0;
    for row in guide.lines().filter(|line| line.contains("| RZ09-")) {
        let mut cells = row.split('|').skip(1);
        let products: Vec<(u16, u16)> = cells
            .next()
            .expect("products")
            .split(',')
            .map(|range| {
                let (first, last) = range.split_once('\u{2013}').unwrap_or((range, range));
                (first.trim().parse().unwrap(), last.trim().parse().unwrap())
            })
            .collect();
        // A number two products share is listed once, as "(both)".
        let mut models: Vec<&str> = cells
            .next()
            .expect("models")
            .split(',')
            .flat_map(|model| {
                let model = model
                    .trim()
                    .trim_start_matches("RZ09")
                    .trim_start_matches('-');
                match model.strip_suffix(" (both)") {
                    Some(shared) => vec![shared; 2],
                    None => vec![model],
                }
            })
            .collect();
        let mut expected: Vec<&str> = PROFILES
            .iter()
            .filter(|profile| {
                products
                    .iter()
                    .any(|(first, last)| (first..=last).contains(&&profile.synapse_product_id))
            })
            .map(|profile| &profile.model_number["RZ09-".len()..])
            .collect();
        models.sort_unstable();
        expected.sort_unstable();
        assert_eq!(models, expected, "{row}");
        listed += models.len();
    }
    assert_eq!(listed, PROFILES.len());
}
