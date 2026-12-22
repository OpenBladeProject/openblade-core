use super::{
    super::{
        Oracle, load_tidal, load_wave_wheel,
        tests::{Failing, base64},
    },
    matrix::Projection,
    settings::{Request, request},
    *,
};
use openblade_domain::profile_set::{LightingSettings, decode, json};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use std::sync::LazyLock;

/// What the managed recorder `WindowsNativeRz090528LightingVectorTests` drew.
static VECTORS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_slice(include_bytes!(
        "../../../../../../tests/data/rz09-0528-lighting-effect-vectors.json"
    ))
    .unwrap()
});

/// A fixed seed; no effect of this model draws anything else.
struct Seed([u8; 32]);

impl Random for Seed {
    fn index(&mut self, _: u32) -> Option<u32> {
        None
    }

    fn seed(&mut self) -> Option<[u8; 32]> {
        Some(self.0)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

fn seed(text: &str) -> Seed {
    let digits = text.as_bytes().as_chunks::<2>().0;
    Seed(std::array::from_fn(|at| {
        u8::from_str_radix(std::str::from_utf8(&digits[at]).unwrap(), 16).unwrap()
    }))
}

/// Decodes a request from the JSON text managed writes it as.
fn settings(value: &Value) -> LightingSettings {
    let json = json::parse(value.as_str().unwrap().as_bytes()).unwrap();
    decode::lighting(&json).unwrap()
}

fn renderer(row: &Value) -> Renderer {
    let Some(Request::Lit(picture)) = request(&settings(&row["settings"])) else {
        panic!("{} is refused", row["name"]);
    };
    Renderer::new(picture, &mut seed(row["seed"].as_str().unwrap())).unwrap()
}

fn canvas(frame: &MatrixFrame) -> Vec<u8> {
    let bytes = |color: &Rgb| [color.red, color.green, color.blue];
    frame.slots().iter().flat_map(bytes).collect()
}

/// The recorder's digest of one frame in each of the six layouts.
fn digest(frame: &MatrixFrame) -> String {
    static LAYOUTS: LazyLock<Vec<Projection>> = LazyLock::new(|| {
        let layouts = VECTORS["layouts"].as_array().unwrap();
        let byte = |id: &Value| u8::try_from(id.as_u64().unwrap()).unwrap();
        layouts
            .iter()
            .map(|id| Projection::new(byte(id)).unwrap())
            .collect()
    });
    let mut hash = Sha256::new();
    hash.update([u8::from(frame.logical_key_colors())]);
    hash.update(canvas(frame));
    for layout in LAYOUTS.iter() {
        hash.update(layout.rows(frame).as_flattened());
    }
    hex(&hash.finalize()[..8])
}

/// The recorder's session frame and Sequence colors.
fn pattern(pattern: u64) -> [Rgb; SLOT_COUNT] {
    std::array::from_fn(|slot| {
        let at = slot as u64;
        if is_hole(slot) {
            Rgb::default()
        } else {
            Rgb {
                red: (at * 5 + pattern) as u8,
                green: (at * 11 + pattern * 2) as u8,
                blue: ((at * 17) ^ pattern) as u8,
            }
        }
    })
}

/// Every request is refused, off or drawn as managed's port decides it.
#[test]
fn requests_are_admitted_and_drawn_as_managed() {
    let tick = VECTORS["settingsTick"].as_i64().unwrap();
    let rows = VECTORS["settings"].as_array().unwrap();
    for row in rows {
        let outcome = match request(&settings(&row["settings"])) {
            None => "refused".to_owned(),
            Some(Request::Off) => "off".to_owned(),
            Some(Request::Lit(picture)) => {
                let mut seed = Seed(std::array::from_fn(|at| at as u8));
                let renderer = Renderer::new(picture, &mut seed).unwrap();
                digest(&renderer.render(tick).unwrap())
            }
        };
        assert_eq!(outcome, row["expect"], "{}", row["name"]);
    }
    let count = |outcome: &str| rows.iter().filter(|row| row["expect"] == outcome).count();
    assert_eq!((rows.len(), count("refused"), count("off")), (67, 39, 2));
}

/// Each effect draws managed's frame, waits managed's delay and takes managed's
/// pulses and session frames through its whole recorded history.
#[test]
fn effects_draw_managed_frames() {
    let rows = VECTORS["effects"].as_array().unwrap();
    let mut frames = 0;
    for row in rows {
        let name = &row["name"];
        let mut renderer = renderer(row);
        let mut last = None;
        for step in row["steps"].as_array().unwrap() {
            if let Some([tick, delay, expect]) = step["render"].as_array().map(Vec::as_slice) {
                let tick = tick.as_i64().unwrap();
                let frame = renderer.render(tick).unwrap();
                assert_eq!(digest(&frame), *expect, "{name} at {tick}");
                // Managed's infinite wait and its null both mean no next frame.
                let delay = delay.as_i64().filter(|&delay| delay != -10_000);
                assert_eq!(renderer.next_delay(tick), delay, "{name} at {tick}");
                last = Some(frame);
                frames += 1;
            } else if let Some([slot, tick, accepted]) = step["pulse"].as_array().map(Vec::as_slice)
            {
                let slot = slot.as_u64().unwrap() as usize;
                let took = renderer.pulse(slot, tick.as_i64().unwrap());
                assert_eq!(took, *accepted, "{name} pulse {slot} at {tick}");
            } else {
                let [picture, hole, accepted] = step["session"].as_array().unwrap().as_slice()
                else {
                    panic!("{step}");
                };
                let mut slots = pattern(picture.as_u64().unwrap());
                if let Some(slot) = hole.as_u64() {
                    slots[slot as usize].blue = 1;
                }
                assert_eq!(
                    renderer.session_frame(slots),
                    *accepted,
                    "{name} hole {hole}"
                );
            }
        }
        // Managed refuses a time before the start, whatever the effect holds.
        for tick in [-1, i64::MIN] {
            assert!(renderer.render(tick).is_none(), "{name} at {tick}");
            assert_eq!(renderer.next_delay(tick), None, "{name} at {tick}");
        }
        if let Some(expect) = row["canvas"].as_str() {
            assert_eq!(hex(&canvas(&last.unwrap())), expect, "{name}");
        }
    }
    assert_eq!((rows.len(), frames), (36, 1127));
}

/// Thousands of consecutive frames at the stream's cadence and after a month of
/// uptime, each in one of the six layouts, hash to managed's.
#[test]
fn long_runs_draw_managed_frames() {
    let layouts: Vec<u8> = serde_json::from_value(VECTORS["layouts"].clone()).unwrap();
    let layouts: Vec<_> = layouts
        .into_iter()
        .map(|id| Projection::new(id).unwrap())
        .collect();
    let rows = VECTORS["sweeps"].as_array().unwrap();
    let mut hash = Sha256::new();
    for row in rows {
        let mut renderer = renderer(row);
        for index in 0..row["count"].as_i64().unwrap() {
            let elapsed = row["start"].as_i64().unwrap() + index * row["step"].as_i64().unwrap();
            if row["pulses"] == true && index % 7 == 0 {
                renderer.pulse(index as usize * 13 % SLOT_COUNT, elapsed);
            }
            let frame = renderer.render(elapsed).unwrap();
            hash.update([u8::from(frame.logical_key_colors())]);
            hash.update(canvas(&frame));
            hash.update(
                layouts[index as usize % layouts.len()]
                    .rows(&frame)
                    .as_flattened(),
            );
            let delay = renderer.next_delay(elapsed).unwrap_or(i64::MIN);
            hash.update(delay.to_le_bytes());
        }
        assert_eq!(
            hex(&hash.finalize_reset()),
            row["expect"],
            "{} from {}",
            row["name"],
            row["start"]
        );
    }
    assert_eq!(rows.len(), 58);
}

/// Managed's own fingerprint of the projection and the row bytes of all 256
/// layout bytes, for spatial and for key colors.
#[test]
fn every_layout_projects_managed_rows() {
    let colors = std::array::from_fn(|slot| Rgb {
        red: slot as u8 + 1,
        green: 255 - slot as u8,
        blue: slot as u8 ^ 0x5A,
    });
    let mut hash = Sha256::new();
    for layout in 0..=u8::MAX {
        let projection = Projection::new(layout).unwrap();
        for logical in [false, true] {
            hash.update([u8::from(logical)]);
            for row in projection.rows(&MatrixFrame::new(colors, logical)) {
                hash.update([0x03, 0x0B]);
                hash.update(row);
            }
            hash.update([0x03, 0x0A, 0x05, 0x00]);
        }
    }
    let fingerprint = hex(&hash.finalize());
    assert_eq!(fingerprint, VECTORS["projectionFingerprint"]);
}

/// Only these effects take a key, and only these a session frame.
#[test]
fn keys_and_session_frames_reach_only_their_effects() {
    for row in VECTORS["effects"].as_array().unwrap() {
        let mut renderer = renderer(row);
        let name = row["name"].as_str().unwrap();
        let keyed = name.starts_with("reactive") || name == "ripple";
        let session = matches!(name, "ambient awareness" | "audio meter");
        assert_eq!(renderer.pulse(20, 0), keyed, "{name}");
        assert_eq!(renderer.session_frame(pattern(1)), session, "{name}");
    }
}

/// A random effect needs its seed; the others draw without a random source.
#[test]
fn a_failed_random_source_refuses_only_the_random_effects() {
    for row in VECTORS["effects"].as_array().unwrap() {
        let Some(Request::Lit(picture)) = request(&settings(&row["settings"])) else {
            panic!();
        };
        let name = row["name"].as_str().unwrap();
        let needs = name.contains("random") && !name.starts_with("starlight");
        let renderer = Renderer::new(picture, &mut Failing);
        assert_eq!(renderer.is_none(), needs, "{name}");
    }
}

/// Each oracle loads from its own reviewed bytes and no others, the RZ09-0581
/// fixtures included.
#[test]
fn oracles_refuse_any_other_bytes_and_identity() {
    assert!(oracle::wave_wheel().is_some() && oracle::tidal().is_some());
    assert_eq!(oracle::fire().unwrap().len(), 171 * SLOT_COUNT);
    let mut wave = oracle::WAVE_WHEEL_FIXTURE.to_vec();
    let mut tidal = oracle::TIDAL_FIXTURE.to_vec();
    let mut fire = oracle::FIRE_FIXTURE.to_vec();
    for bytes in [&mut wave, &mut tidal, &mut fire] {
        bytes.push(b' ');
    }
    assert!(load_wave_wheel(&wave, &oracle::WAVE_WHEEL).is_none());
    assert!(load_tidal(&tidal, &oracle::TIDAL).is_none());
    assert!(oracle::load_fire(&fire, &oracle::FIRE).is_none());
    use super::super as rz09_0581;
    assert!(load_wave_wheel(rz09_0581::WAVE_WHEEL_FIXTURE, &oracle::WAVE_WHEEL).is_none());
    assert!(load_tidal(rz09_0581::TIDAL_FIXTURE, &oracle::TIDAL).is_none());
    assert!(load_wave_wheel(oracle::WAVE_WHEEL_FIXTURE, &rz09_0581::WAVE_WHEEL).is_none());
    assert!(load_tidal(oracle::TIDAL_FIXTURE, &rz09_0581::TIDAL).is_none());
}

/// The fixture after `change`, with a review that pins the new bytes.
fn altered(fixture: &[u8], reviewed: Oracle, change: impl FnOnce(&mut Value)) -> (Vec<u8>, Oracle) {
    let mut document: Value = serde_json::from_slice(fixture).unwrap();
    change(&mut document);
    let bytes = serde_json::to_vec(&document).unwrap();
    // Leaked: the pin is a constant everywhere else.
    let sha256 = String::leak(hex(&Sha256::digest(&bytes)));
    (bytes, Oracle { sha256, ..reviewed })
}

/// A document that keeps the pin of its own bytes still has to hold every
/// reviewed value.
#[test]
fn oracles_refuse_altered_members() {
    let wave = |change: fn(&mut Value)| {
        let (bytes, of) = altered(oracle::WAVE_WHEEL_FIXTURE, oracle::WAVE_WHEEL, change);
        load_wave_wheel(&bytes, &of).is_some()
    };
    let tidal = |change: fn(&mut Value)| {
        let (bytes, of) = altered(oracle::TIDAL_FIXTURE, oracle::TIDAL, change);
        load_tidal(&bytes, &of).is_some()
    };
    let fire = |change: fn(&mut Value)| {
        let (bytes, of) = altered(oracle::FIRE_FIXTURE, oracle::FIRE, change);
        oracle::load_fire(&bytes, &of).is_some()
    };
    assert!(wave(|_| ()) && tidal(|_| ()) && fire(|_| ()));
    let common: [fn(&mut Value); 13] = [
        |root| root["schemaVersion"] = 2.into(),
        |root| root["evidenceRole"] = "SanitizedWaveWheelMatrixOracle".into(),
        |root| root["sourceEvidenceId"] = "another".into(),
        |root| root["target"]["modelNumber"] = "RZ09-0581".into(),
        |root| root["target"]["vendorIdHex"] = "1533".into(),
        |root| root["target"]["productIdHex"] = "02E0".into(),
        |root| root["target"]["bios"] = "3.01".into(),
        |root| root["cycleMilliseconds"] = 1.into(),
        |root| root["frameIntervalMilliseconds"] = 1.into(),
        |root| root["frameCount"] = 1.into(),
        |root| root["slotCount"] = 101.into(),
        |root| root["target"]["added"] = 1.into(),
        |root| root["added"] = 1.into(),
    ];
    for (index, change) in common.into_iter().enumerate() {
        assert!(!wave(change) && !tidal(change) && !fire(change), "{index}");
    }
    let templates: [fn(&mut Value); 9] = [
        |root| root["templates"][0]["direction"] = "Up".into(),
        |root| root["templates"][0]["direction"] = root["templates"][1]["direction"].clone(),
        |root| root["templates"][0]["encoding"] = "raw".into(),
        |root| root["templates"][0]["uncompressedBytes"] = 1.into(),
        |root| root["templates"][0]["startSeconds"] = "0".into(),
        |root| root["templates"][0]["firstSourceFrame"] = "0".into(),
        |root| root["templates"][0]["lastSourceFrame"] = "0".into(),
        |root| root["templates"][0]["added"] = 1.into(),
        |root| {
            root["templates"][0]
                .as_object_mut()
                .unwrap()
                .remove("sourceActionId");
        },
    ];
    for (index, change) in templates.into_iter().enumerate() {
        assert!(!wave(change) && !tidal(change), "template {index}");
    }
    let colors: [fn(&mut Value); 2] = [
        |root| root["capturedColor1RgbHex"] = "0000FF".into(),
        |root| root["capturedColor2RgbHex"] = "00FF00".into(),
    ];
    for (index, change) in colors.into_iter().enumerate() {
        assert!(!tidal(change), "color {index}");
    }
    let own: [fn(&mut Value); 6] = [
        |root| root["sourceActionId"] = "wave-select".into(),
        |root| root["startupFadeMilliseconds"] = 3501.into(),
        |root| root["encoding"] = "raw".into(),
        |root| root["uncompressedBytes"] = 1.into(),
        |root| root["firstSourceFrame"] = "0".into(),
        |root| root["lastSourceFrame"] = "0".into(),
    ];
    for (index, change) in own.into_iter().enumerate() {
        assert!(!fire(change), "fire {index}");
    }
}

/// `raw` as a template holds it: one stored deflate block, in base64.
fn packed(raw: &[u8]) -> Value {
    let length = u16::try_from(raw.len()).unwrap();
    let mut bytes = vec![1];
    bytes.extend(length.to_le_bytes());
    bytes.extend((!length).to_le_bytes());
    bytes.extend(raw);
    base64(&bytes).into()
}

/// Captured colors are black exactly on this model's holes, Tidal values are
/// zero there and at most a full channel, and Fire has no blue.
#[test]
fn oracles_refuse_values_the_captures_cannot_hold() {
    const HOLE: usize = 17;
    const KEY: usize = 18;
    let color = |red, green, blue| Rgb { red, green, blue };
    let colors = |frames: &[Rgb], slot: usize, color: Rgb| {
        let mut frames = frames.to_vec();
        frames[slot] = color;
        let bytes = |color: &Rgb| [color.red, color.green, color.blue];
        packed(&frames.iter().flat_map(bytes).collect::<Vec<_>>())
    };
    let fire = |slot, color| {
        let data = colors(oracle::fire().unwrap(), slot, color);
        let (bytes, of) = altered(oracle::FIRE_FIXTURE, oracle::FIRE, |root| {
            root["data"] = data
        });
        oracle::load_fire(&bytes, &of).is_some()
    };
    assert!(fire(KEY, color(1, 0, 0)));
    assert!(!fire(KEY, color(1, 0, 1)) && !fire(KEY, color(0, 0, 0)));
    assert!(!fire(HOLE, color(1, 0, 0)));
    // The first template is any of the four; its frames only need to be valid.
    let wave = |slot, color| {
        let data = colors(&oracle::wave_wheel().unwrap().wave_leftward, slot, color);
        let (bytes, of) = altered(oracle::WAVE_WHEEL_FIXTURE, oracle::WAVE_WHEEL, |root| {
            root["templates"][0]["data"] = data
        });
        load_wave_wheel(&bytes, &of).is_some()
    };
    assert!(wave(KEY, color(0, 0, 1)));
    assert!(!wave(KEY, color(0, 0, 0)) && !wave(HOLE, color(1, 0, 0)));
    let tidal = |slot: usize, value: i16| {
        let mut values = oracle::tidal().unwrap().leftward.clone();
        values[slot] = value;
        let bytes = |value: &i16| value.to_le_bytes();
        let data = packed(&values.iter().flat_map(bytes).collect::<Vec<_>>());
        let (bytes, of) = altered(oracle::TIDAL_FIXTURE, oracle::TIDAL, |root| {
            root["templates"][0]["data"] = data
        });
        load_tidal(&bytes, &of).is_some()
    };
    assert!(tidal(KEY, -255) && tidal(KEY, 255));
    assert!(!tidal(KEY, -256) && !tidal(KEY, 256) && !tidal(HOLE, 1));
}

/// What a frame costs, for the guide. Run it alone, in a release build:
/// `cargo test --release ... frame_cost -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn frame_cost() {
    let projection = Projection::new(255).unwrap();
    for row in VECTORS["effects"].as_array().unwrap() {
        let mut renderer = renderer(row);
        for slot in 0..SLOT_COUNT {
            renderer.pulse(slot, slot as i64);
        }
        let started = std::time::Instant::now();
        const FRAMES: i64 = 20_000;
        for index in 0..FRAMES {
            // Inside every pulse's life.
            let frame = renderer.render(1_000 + index * 350).unwrap();
            std::hint::black_box(projection.rows(&frame));
        }
        let nanoseconds = started.elapsed().as_nanos() / FRAMES as u128;
        println!("{:>8} ns {}", nanoseconds, row["name"]);
    }
}
