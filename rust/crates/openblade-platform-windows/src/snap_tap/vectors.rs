//! The managed-recorded rows (`snap-tap-windows-vectors.txt`, written by
//! `SnapTapWindowsNativeVectorTests` from `SnapTapWindowsHookLoop`,
//! `SnapTapPriorityCore` and `SnapTapKeyReleaseAdmission`) replayed through
//! the policy. The Agent crate replays the marker and status rows.
use super::*;

const VECTORS: &str = include_str!(
    "../../../../../tools/openblade-windows-host/tests/data/snap-tap-windows-vectors.txt"
);
const TARGET: Context = Context {
    foreground: 1,
    layout: 1,
};

fn rows(kind: &str) -> impl Iterator<Item = Vec<&'static str>> {
    let prefix = format!("{kind}|");
    VECTORS
        .lines()
        .filter(move |line| line.starts_with(&prefix))
        .map(|line| line.split('|').skip(1).collect())
}

fn admission() -> Admission<'static> {
    Admission {
        bios_manufacturer: "Razer",
        bios_product: "Blade 16 - RZ09-0581",
        system_manufacturer: "Razer",
        system_product: "Blade 16 - RZ09-0581",
        active_console: true,
        controllers_complete: true,
        competing_controller: false,
    }
}

fn start(speed: u32) -> SnapTap {
    let ownership = OwnershipAdmission {
        driver_marker_clear: true,
        acquire_windows_marker: || true,
    };
    let mut state = SnapTap::start(admission().rejection(), Some(speed), false, ownership, || 0)
        .unwrap()
        .unwrap();
    state.reconcile(TARGET, true, true);
    assert_eq!(state.status(), Status::Armed);
    state
}

/// The managed sender: every batch is accepted, except that the first one may
/// be short (`short`) or end in an exception (`throw`, an uncertain outcome).
struct Sink {
    at: u64,
    mode: &'static str,
    failed: bool,
    batches: Vec<String>,
}

impl Sink {
    fn new(mode: &'static str) -> Self {
        Self {
            at: 0,
            mode,
            failed: false,
            batches: Vec::new(),
        }
    }

    fn take(&mut self) -> String {
        let batches = std::mem::take(&mut self.batches);
        if batches.is_empty() {
            "-".into()
        } else {
            batches.join(",")
        }
    }
}

impl Output for Sink {
    fn observe(&mut self) -> Observation {
        Observation {
            at: self.at,
            context: TARGET,
            active_console: true,
            stop_requested: false,
        }
    }

    fn submit(&mut self, batch: Batch) -> Submission {
        let stroke =
            |stroke: Stroke| format!("{:?}{}", stroke.key, if stroke.down { '+' } else { '-' });
        self.batches.push(match batch {
            Batch::One(one) => stroke(one),
            Batch::Pair(first, second) => stroke(first) + &stroke(second),
        });
        if self.mode != "accept" && !self.failed {
            self.failed = true;
            return if self.mode == "short" {
                Submission::Count {
                    accepted: 0,
                    completed_at: self.at,
                }
            } else {
                Submission::Uncertain
            };
        }
        Submission::Count {
            accepted: batch.count(),
            completed_at: self.at,
        }
    }
}

fn edge(text: &str) -> HookEvent {
    HookEvent {
        scan: if text.starts_with('A') { 0x1e } else { 0x20 },
        flags: 0,
        message: if text.ends_with('+') { 0x100 } else { 0x101 },
    }
}

fn decision(result: Decision) -> &'static str {
    match (result.handled, result.suppress) {
        (false, false) => "p",
        (true, false) => "f",
        (true, true) => "s",
        (false, true) => "b",
    }
}

fn winner(state: &SnapTap) -> &'static str {
    match state.winner() {
        Some(Key::A) => "A",
        Some(Key::D) => "D",
        None => "-",
    }
}

fn key(state: &mut SnapTap, sink: &mut Sink, at: u64, text: &str) -> Decision {
    sink.at = at;
    state.refresh(at, &admission());
    let observation = sink.observe();
    state.on_key(observation, Some(edge(text)), sink)
}

#[test]
fn the_repeat_cadence_is_managed_for_every_keyboard_speed() {
    let mut count = 0;
    for row in rows("cadence") {
        let speed: u32 = row[0].parse().unwrap();
        assert_eq!(
            repeat_cadence(speed),
            row[1].parse::<u64>().unwrap(),
            "speed {speed}"
        );
        count += 1;
    }
    assert_eq!(count, 32);
}

#[test]
fn key_release_admission_matches_managed() {
    let mut count = 0;
    for row in rows("release") {
        let (a, d) = row[0].split_once(',').unwrap();
        let [a, d] = [a, d].map(|key| u32::from_str_radix(key, 16).unwrap());
        let states: Vec<(i32, i16)> = if row[1] == "-" {
            Vec::new()
        } else {
            row[1]
                .split(',')
                .map(|state| {
                    let (key, kind) = state.split_at(state.len() - 1);
                    let value = if kind == "d" { i16::MIN } else { 1 };
                    (i32::from_str_radix(key, 16).unwrap(), value)
                })
                .collect()
        };
        let read = |key: i32| {
            states
                .iter()
                .find(|(down, _)| *down == key)
                .map_or(0, |(_, value)| *value)
        };
        let map = |scan| match scan {
            0x1e => a,
            0x20 => d,
            _ => 0,
        };
        assert_eq!(pair_released(map, read), row[2] == "1", "{row:?}");
        assert_eq!(virtual_keys_released(read), row[3] == "1", "{row:?}");
        count += 1;
    }
    assert!(count >= 18);
}

#[test]
fn exact_host_admission_matches_managed() {
    let mut count = 0;
    for row in rows("admit") {
        // The native readers never produce a null: a missing value is empty.
        let text = |value: &'static str| if value == "~" { "" } else { value };
        let snapshot = Admission {
            bios_manufacturer: text(row[0]),
            bios_product: text(row[1]),
            system_manufacturer: text(row[2]),
            system_product: text(row[3]),
            active_console: row[4] == "1",
            controllers_complete: row[5] == "1",
            competing_controller: row[6] == "1",
        };
        let rejection = snapshot.rejection().map(|reason| format!("{reason:?}"));
        assert_eq!(rejection.as_deref().unwrap_or("-"), row[7], "{row:?}");
        count += 1;
    }
    assert!(count >= 25);
}

/// Every five-edge order with every send accepted, and every four-edge order
/// with the first send short or uncertain, then a stop in the same focus.
#[test]
fn every_recorded_edge_order_matches_managed() {
    let mut count = 0;
    for row in rows("order") {
        let mode = match row[0] {
            "accept" => "accept",
            "short" => "short",
            "throw" => "throw",
            other => panic!("unknown mode {other}"),
        };
        let mut state = start(31);
        let mut sink = Sink::new(mode);
        let expected: Vec<_> = row[2].split(' ').collect();
        for (index, text) in row[1].split(' ').enumerate() {
            let result = key(&mut state, &mut sink, 0, text);
            let actual = format!("{}:{}:{}", decision(result), winner(&state), sink.take());
            assert_eq!(actual, expected[index], "{row:?} edge {index}");
        }
        state.stop(
            Observation {
                stop_requested: true,
                ..sink.observe()
            },
            &mut sink,
        );
        assert_eq!(sink.take(), row[3], "{row:?} stop");
        assert_eq!(format!("{:?}", state.status()), row[4], "{row:?}");
        let failure = state.failure().map_or_else(
            || "-".to_owned(),
            |failure| {
                let mark = if failure.output_uncertain { "!" } else { "" };
                format!("{:?}{mark}", failure.reason)
            },
        );
        assert_eq!(failure, row[5], "{row:?}");
        count += 1;
    }
    assert_eq!(count, 1024 + 2 * 256);
}

#[test]
fn restored_repeat_timing_matches_managed() {
    let mut count = 0;
    for row in rows("repeat") {
        let mut state = start(row[0].parse().unwrap());
        let mut sink = Sink::new("accept");
        let expected: Vec<_> = row[2].split(' ').collect();
        for (index, step) in row[1].split(' ').enumerate() {
            let (at, op) = step.split_once(':').unwrap();
            let at: u64 = at.parse().unwrap();
            let decision = if op == "T" {
                sink.at = at;
                state.refresh(at, &admission());
                state.repeat(at, false, &mut sink);
                "-"
            } else {
                decision(key(&mut state, &mut sink, at, op))
            };
            let actual = format!("{decision}:{}:{}", winner(&state), sink.take());
            assert_eq!(actual, expected[index], "{row:?} step {index}");
        }
        count += 1;
    }
    assert_eq!(count, 15);
}

const DRIVER_VECTORS: &str = include_str!(
    "../../../../../tools/openblade-windows-host/tests/data/snap-tap-driver-vectors.txt"
);

fn driver_rows(kind: &str) -> impl Iterator<Item = Vec<&'static str>> {
    let prefix = format!("{kind}|");
    DRIVER_VECTORS
        .lines()
        .filter(move |line| line.starts_with(&prefix))
        .map(|line| line.split('|').skip(1).collect())
}

#[test]
fn every_driver_profile_and_lookup_matches_managed() {
    let recorded: Vec<Vec<&str>> = driver_rows("profile").collect();
    assert_eq!(recorded.len(), profile::PROFILES.len());
    for (profile, row) in profile::PROFILES.iter().zip(recorded) {
        let bit = |value: bool| if value { "1" } else { "0" };
        let actual = [
            profile.product_name.to_owned(),
            profile.product_id.to_owned(),
            bit(profile.automatic_installation_available).to_owned(),
            bit(profile.physically_validated).to_owned(),
            profile.device_service(),
            profile.device_file_name(),
            profile.control_instance_prefix(),
            profile.control_ancestor_prefix(),
            profile.keyboard_hardware_id(),
            profile.keyboard_instance_prefix(),
            profile.keyboard_ancestor_prefix(),
        ];
        assert_eq!(actual, row[..], "{}", profile.product_name);
    }
    let mut count = 0;
    for row in driver_rows("find") {
        let value = |text: &'static str| (text != "<null>").then_some(text);
        let found = profile::find(value(row[0]), value(row[1]), value(row[2]), value(row[3]));
        assert_eq!(
            found.map_or("~", |profile| profile.product_name),
            row[4],
            "{row:?}"
        );
        // The Windows backend admits exactly the models the lookup finds.
        let admission = Admission {
            bios_manufacturer: row[0],
            bios_product: row[1],
            system_manufacturer: row[2],
            system_product: row[3],
            ..admission()
        };
        let all_present = row[..4].iter().all(|text| *text != "<null>");
        if all_present {
            assert_eq!(
                admission.rejection() == Some(Reason::UnsupportedModel),
                found.is_none(),
                "{row:?}"
            );
        }
        count += 1;
    }
    assert_eq!(count, 20);
}
