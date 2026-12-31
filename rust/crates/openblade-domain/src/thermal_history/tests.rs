use super::*;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
};
#[derive(Default)]
struct Memory {
    files: RefCell<BTreeMap<String, Vec<u8>>>,
    cut: Cell<usize>,
    step: Cell<usize>,
}
impl Memory {
    fn point(&self) -> io::Result<()> {
        let n = self.step.get() + 1;
        self.step.set(n);
        if n == self.cut.get() {
            Err(deny())
        } else {
            Ok(())
        }
    }
    /// Cut before the file, empty, half written and complete.
    fn write(&self, n: &str, b: &[u8]) -> io::Result<()> {
        for length in [0, b.len() / 2, b.len()] {
            self.point()?;
            self.files
                .borrow_mut()
                .insert(n.into(), b[..length].to_vec());
        }
        self.point()
    }
}
const KINDS: [&str; 3] = ["segment", "checkpoint", "roll"];
/// The cuts of one roll: four for each of its four files, and the rename.
const CUTS: usize = 17;
/// Managed `IpcJsonValidation` refuses a member name it cannot decode as a
/// malformed message (`IpcJsonValidationTests`), at any depth.
#[test]
fn member_names_that_are_not_valid_text_are_refused() {
    for (before, after) in [
        ("{\"", "\":1}"),
        ("{\"nested\":{\"", "\":1}}"),
        ("[{\"nested\":[{\"", "\":1}]}]"),
    ] {
        for name in [
            br"\ud800".as_slice(),
            br"\udc00",
            br"a\ud800b",
            &[0xFF],
            &[0xC3],
            &[0xED, 0xA0, 0x80],
        ] {
            let payload = [before.as_bytes(), name, after.as_bytes()].concat();
            assert!(validate_json_members(&payload).is_err(), "{name:?}");
        }
        for name in [r"\u0061", r"\ud83d\ude00", "\u{e9}"] {
            let payload = format!("{before}{name}{after}");
            validate_json_members(payload.as_bytes()).unwrap();
        }
    }
}
impl Backend for Memory {
    fn read(&self, n: &str, max: usize) -> io::Result<Option<Vec<u8>>> {
        let b = self.files.borrow().get(n).cloned();
        if b.as_ref().is_some_and(|b| b.len() > max) {
            return Err(deny());
        }
        Ok(b)
    }
    fn once(&self, _: Change, n: &str, b: &[u8], cut: bool) -> io::Result<()> {
        if self.files.borrow().contains_key(n) != cut {
            return Err(deny());
        }
        self.write(n, b)
    }
    fn publish_active(&self, _: Change, e: Option<&[u8]>, b: &[u8], cut: bool) -> io::Result<()> {
        if self.files.borrow().get(ACTIVE).map(Vec::as_slice) != e
            || self.files.borrow().contains_key(STAGING) != cut
        {
            return Err(deny());
        }
        self.write(STAGING, b)?;
        self.files.borrow_mut().insert(ACTIVE.into(), b.to_vec());
        self.files.borrow_mut().remove(STAGING);
        self.point()
    }
    fn namespace(&self, seq: u64) -> io::Result<Left> {
        let files = self.files.borrow();
        let roll = [
            name("segment", seq + 1),
            name("checkpoint", seq + 1),
            name("roll", seq + 1),
            STAGING.into(),
        ];
        let left = left_files(roll.each_ref().map(|name| files.contains_key(name)))?;
        let sealed = (1..=seq).flat_map(|n| KINDS.map(|kind| name(kind, n)));
        let known: Vec<_> = sealed
            .chain(roll)
            .chain([ACTIVE.into(), PENDING.into()])
            .collect();
        if files.keys().any(|name| !known.contains(name))
            || known[..seq as usize * 3]
                .iter()
                .any(|name| !files.contains_key(name))
        {
            return Err(deny());
        }
        Ok(left)
    }
}
type Join<'a> = &'a mut dyn FnMut(&Entry, &[u8]) -> io::Result<()>;
/// `view` against a full authentication, as a process's first read.
fn authenticated(b: &Memory, view: &View, join: Join<'_>) -> io::Result<Sealed> {
    let sealed = Sealed::authenticate(b, view.sequence, &mut *join)?;
    sealed.precedes(view)?;
    sealed.continues(&view.tail, &view.dropped, join)?;
    Ok(sealed)
}
fn inspect(
    b: &Memory,
    view: &View,
    mut join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    authenticated(b, view, &mut join)?;
    if b.namespace(view.sequence)? != Left::Nothing {
        return Err(deny_roll());
    }
    Ok(())
}
fn recover(
    b: &Memory,
    view: View,
    join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
) -> io::Result<View> {
    recover_as(b, view, Change::Full, join)
}
/// The same for the `change` that was begun. A process that did not begin it
/// accepts the files as well.
fn recover_as(
    b: &Memory,
    view: View,
    change: Change,
    mut join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
) -> io::Result<View> {
    let sealed = authenticated(b, &view, &mut join)?;
    let left = b.namespace(view.sequence)?;
    if left == Left::Nothing {
        return Ok(view);
    }
    Roll::explained(b, &view, &sealed, left, &mut join)?;
    let sealed = Roll::unfinished(b, &view, &sealed, left, change, join)?.finish(b, &view)?;
    let view = active(b.read(ACTIVE, SEGMENT + 2048)?)?;
    sealed.precedes(&view)?;
    Ok(view)
}
/// What the tail holds afterwards.
fn reserve(
    b: &Memory,
    expected: Option<&[u8]>,
    needed: usize,
    mut join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
) -> io::Result<Vec<u8>> {
    let view = active(b.read(ACTIVE, SEGMENT + 2048)?)?;
    let sealed = authenticated(b, &view, &mut join)?;
    b.namespace(view.sequence)?;
    assert_eq!(view.tail, expected.unwrap_or_default());
    Ok(match super::reserve(b, &view, &sealed, needed, join)? {
        Some(_) => vec![],
        None => view.tail,
    })
}
/// The last sealed row is settled, so only the tail itself says that there
/// is nothing to seal.
#[test]
fn a_roll_of_no_rows_is_refused() {
    let vector = vector();
    let rows = vector["segment"].as_str().unwrap().as_bytes();
    let view = |rows: &[u8]| View {
        physical: None,
        tail: rows.to_vec(),
        sequence: 0,
        head: "0".repeat(64),
        dropped: Dropped::default(),
    };
    let empty = |sealed: &Sealed| {
        Roll::new(sealed, &view(&[]), |_, _| Ok(())).is_err()
            && Roll::split(sealed, &view(&[]), |_, _| Ok(())).is_err()
    };
    let first = Sealed::authenticate(&Memory::default(), 0, |_, _| Ok(())).unwrap();
    assert!(empty(&first));
    let sealed = Roll::new(&first, &view(rows), |_, _| Ok(())).unwrap().next;
    assert!(sealed.last.is_some());
    assert!(empty(&sealed));
}
fn vector() -> serde_json::Value {
    serde_json::from_str(include_str!(
        "../../../../../tools/openblade-windows-host/tests/data/thermal-history-v1.json"
    ))
    .unwrap()
}
#[test]
fn rows_report_the_owners_they_leave_live() {
    let fan: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../tools/openblade-windows-host/tests/data/fan-history-v3.json"
    ))
    .unwrap();
    let tfc: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../tools/openblade-windows-host/tests/data/temporary-charge-history-v1.json"
    ))
    .unwrap();
    let owners = |raw: &serde_json::Value| {
        rows_with_owners(raw.as_str().unwrap().as_bytes(), |_, _| Ok(()))
            .unwrap()
            .2
    };
    let case = |name: &str| {
        let cases = tfc["cases"].as_array().unwrap();
        owners(&cases.iter().find(|c| c["name"] == name).unwrap()["journal"])
    };
    let owned = owners(&fan["owned"]);
    assert_eq!(owned.fan.unwrap().progress, 30);
    assert!(owned.temporary.is_none());
    // A cleanup (50), an observed handback (51) and one after a retired
    // request (6) each end the ownership.
    for key in [
        "released",
        "observedAutomatic",
        "retiredThenObservedAutomatic",
    ] {
        assert!(owners(&fan[key]).fan.is_none(), "{key}");
    }
    let enabled = case("enable").temporary.unwrap();
    assert_eq!(
        (enabled.progress, enabled.tfc.unwrap().cancel_ids),
        (72, Some(core::array::from_fn(|i| 108 + i as u8)))
    );
    // A known-unsent cancel (6) leaves the enable live, and a settled
    // cancel ends it.
    let unsent = tfc["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "source-cancel-fresh-ids-after-known-unsent");
    let rows: Vec<&str> = unsent.unwrap()["journal"]
        .as_str()
        .unwrap()
        .split_inclusive('\n')
        .collect();
    let before_retry = rows[..6].concat();
    let live = rows_with_owners(before_retry.as_bytes(), |_, _| Ok(()))
        .unwrap()
        .2;
    assert_eq!(live.temporary.unwrap().progress, 72);
    for name in [
        "source-cancel-fresh-ids-after-known-unsent",
        "cancel-off-unknown-policy",
        "fresh-ids-bound-resets-at-next-enable",
    ] {
        assert!(case(name).temporary.is_none(), "{name}");
    }
}
/// The managed reader consumes the same journals.
#[test]
fn custom_rows_carry_their_settings_and_four_setters() {
    let v = vector();
    let custom = &v["customRows"];
    let requested: PerformanceOverride =
        serde_json::from_str(custom["requested"].as_str().unwrap()).unwrap();
    requested.validate().unwrap();
    assert_eq!(
        serde_json::to_string(&requested).unwrap(),
        custom["requested"].as_str().unwrap()
    );
    assert_eq!(
        digest(&serde_json::to_vec(&requested).unwrap()),
        custom["intent"].as_str().unwrap()
    );
    for (key, admitted) in [("admitted", true), ("refused", false)] {
        for case in custom[key].as_array().unwrap() {
            let journal = case["journal"].as_str().unwrap().as_bytes();
            assert_eq!(
                rows(journal, |_, _| Ok(())).is_ok(),
                admitted,
                "{}",
                case["name"]
            );
        }
    }
    // CPU Boost, GPU High and maximum fans are written settings.
    let boundary = &custom["boundary"];
    let settings = boundary["requested"].as_str().unwrap();
    let requested: PerformanceOverride = serde_json::from_str(settings).unwrap();
    requested.validate().unwrap();
    assert_eq!(serde_json::to_string(&requested).unwrap(), settings);
    assert_eq!(
        digest(&serde_json::to_vec(&requested).unwrap()),
        boundary["intent"].as_str().unwrap()
    );
    let complete = custom["admitted"][0]["journal"]
        .as_str()
        .unwrap()
        .replace(custom["requested"].as_str().unwrap(), settings)
        .replace(
            custom["intent"].as_str().unwrap(),
            boundary["intent"].as_str().unwrap(),
        );
    assert!(complete.contains("\"cpu\":3"));
    rows(complete.as_bytes(), |_, _| Ok(())).unwrap();
}
/// An owned HyperBoost entry (destination 100) is the enable pair's own
/// chain and stores no override; a reader without owned HyperBoost refuses
/// every such journal. The managed reader consumes the same journals.
#[test]
fn hyperboost_rows_are_the_enable_pair_without_a_requested_override() {
    let v = vector();
    for (key, admitted) in [("admitted", true), ("refused", false)] {
        let cases = v["hyperBoostRows"][key].as_array().unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let journal = case["journal"].as_str().unwrap().as_bytes();
            assert_eq!(
                rows(journal, |_, _| Ok(())).is_ok(),
                admitted && cfg!(feature = "hyperboost"),
                "{}",
                case["name"]
            );
        }
    }
}
/// Leaving HyperBoost for a battery preset journals the restore pair as
/// 80-83 first; a reader without the restore sequence refuses every such
/// journal. The managed reader consumes the same journals.
#[test]
fn hyperboost_exit_rows_journal_the_restore_pair_first() {
    let v = vector();
    let rows_vector = &v["hyperBoostExitRows"];
    for (key, admitted) in [("admitted", true), ("refused", false)] {
        let cases = rows_vector[key].as_array().unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let journal = case["journal"].as_str().unwrap().as_bytes();
            assert_eq!(
                rows(journal, |_, _| Ok(())).is_ok(),
                admitted && cfg!(feature = "hyperboost-exit"),
                "{}",
                case["name"]
            );
        }
    }
}
#[test]
fn canonical_shared_grammar_and_original_generation_commitment() {
    let v = vector();
    let segment = v["segment"].as_str().unwrap().as_bytes();
    // Every admitted RZ09-0581 pair destination (Silent, Balanced,
    // Performance, Battery Saver, Battery Balanced) is a valid row; Custom
    // without its settings and out-of-range values are denied with a
    // valid intent digest.
    for (key, admitted) in [("admitted", true), ("refused", false)] {
        for row in v["presetRows"][key].as_array().unwrap() {
            let text = std::str::from_utf8(segment)
                .unwrap()
                .replace(
                    "\"requested\":{\"value\":1,",
                    &format!("\"requested\":{{\"value\":{},", row["value"]),
                )
                .replace(
                    v["intent"].as_str().unwrap(),
                    row["intent"].as_str().unwrap(),
                )
                .replace(
                    "\"destination\":1",
                    &format!("\"destination\":{}", row["destination"]),
                );
            assert_eq!(text.matches(row["intent"].as_str().unwrap()).count(), 2);
            assert_eq!(
                rows(text.as_bytes(), |_, _| Ok(())).is_ok(),
                admitted,
                "{row}"
            );
        }
    }
    // A destination alone still needs its own valid value range.
    for destination in [6, -1] {
        let text = std::str::from_utf8(segment).unwrap().replace(
            "\"destination\":1",
            &format!("\"destination\":{destination}"),
        );
        assert!(rows(text.as_bytes(), |_, _| Ok(())).is_err());
    }
    let cp = Checkpoint::parse(v["checkpoint"].as_str().unwrap().as_bytes()).unwrap();
    assert_eq!(cp.segment, digest(segment));
    assert_eq!(cp.records, 2);
    let view = active(Some(v["active"].as_str().unwrap().as_bytes().to_vec())).unwrap();
    assert_eq!(view.sequence, 1);
    assert_eq!(view.head, digest(&cp.bytes()));
    let mut commitment = digest(&lines(
        "OpenBlade.ThermalGeneration.v1",
        &[
            "1".repeat(32),
            "2".repeat(32),
            format!("{}-service", "3".repeat(64)),
        ],
    ));
    rows(segment, |e, raw| {
        assert_eq!(e.intent, v["intent"].as_str().unwrap());
        commitment = digest(&lines(
            "OpenBlade.ThermalGenerationRow.v1",
            &[
                commitment.clone(),
                digest(raw),
                digest(v["owner"].as_str().unwrap().as_bytes()),
            ],
        ));
        Ok(())
    })
    .unwrap();
    assert_eq!(commitment, v["generation"].as_str().unwrap());
    for bad in v["rejectedRows"].as_array().unwrap() {
        assert!(rows(bad.as_str().unwrap().as_bytes(), |_, _| Ok(())).is_err());
    }
    let b = Memory::default();
    for (n, k) in [
        ("segment", "segment"),
        ("checkpoint", "checkpoint"),
        ("roll", "roll"),
    ] {
        b.files
            .borrow_mut()
            .insert(name(n, 1), v[k].as_str().unwrap().as_bytes().to_vec());
    }
    b.files
        .borrow_mut()
        .insert(ACTIVE.into(), view.physical.clone().unwrap());
    inspect(&b, &view, |_, _| Ok(())).unwrap();
}
/// Every state a cut roll leaves is finished from the old journal alone,
/// also where the finishing is cut again, and it ends as the roll that was
/// not cut: the same rows, sealed once.
#[test]
fn a_roll_cut_at_any_point_is_finished_to_the_same_files() {
    let v = vector();
    let original = v["segment"].as_str().unwrap().as_bytes().to_vec();
    let rolling = |cut: usize| {
        let b = Memory::default();
        b.files.borrow_mut().insert(ACTIVE.into(), original.clone());
        b.cut.set(cut);
        let result = reserve(&b, Some(&original), SEGMENT, |_, _| Ok(()));
        assert_eq!(result.is_ok(), cut == 0 || cut > CUTS, "{cut}");
        b
    };
    let finish = |b: &Memory| {
        let view = active(b.read(ACTIVE, SEGMENT + 2048).unwrap()).unwrap();
        recover(b, view, |_, _| Ok(()))
    };
    let whole = rolling(CUTS + 1);
    assert_eq!(whole.step.get(), CUTS);
    assert_eq!(whole.files.borrow()[&name("segment", 1)], original);
    for cut in 1..=CUTS {
        for again in 0..=CUTS {
            let b = rolling(cut);
            b.step.set(0);
            b.cut.set(again);
            let finished = finish(&b);
            assert_eq!(finished.is_ok(), again == 0 || again > b.step.get());
            b.cut.set(0);
            if b.files.borrow().len() > 1 {
                let view = finish(&b).unwrap();
                inspect(&b, &view, |_, _| Ok(())).unwrap();
                assert_eq!(*b.files.borrow(), *whole.files.borrow(), "{cut} {again}");
            } else {
                assert_eq!(cut, 1, "only a roll that wrote nothing leaves nothing");
                assert_eq!(b.files.borrow()[ACTIVE], original);
            }
        }
    }
}
/// What no roll of the journal leaves refuses, and nothing is written:
/// a stage of a row, a changed byte in a file before the last, a last file
/// longer than its bytes, files out of order or of another sequence, and
/// a journal that a roll would not have sealed.
#[test]
fn files_that_no_cut_of_this_roll_leaves_are_refused() {
    let v = vector();
    let original = v["segment"].as_str().unwrap().as_bytes().to_vec();
    let b = Memory::default();
    b.files.borrow_mut().insert(ACTIVE.into(), original.clone());
    // Cut right before the rename: every file is complete.
    b.cut.set(CUTS - 1);
    assert!(reserve(&b, Some(&original), SEGMENT, |_, _| Ok(())).is_err());
    let complete = b.files.borrow().clone();
    assert_eq!(complete.len(), 5);
    let roll = [
        name("segment", 1),
        name("checkpoint", 1),
        name("roll", 1),
        STAGING.to_owned(),
    ];
    let refused = |case: &str, files: BTreeMap<String, Vec<u8>>| {
        let b = Memory {
            files: RefCell::new(files.clone()),
            ..Memory::default()
        };
        let view = active(b.read(ACTIVE, SEGMENT + 2048).unwrap()).unwrap();
        assert!(recover(&b, view, |_, _| Ok(())).is_err(), "{case}");
        assert_eq!(*b.files.borrow(), files, "{case}");
    };
    let prepared = original[..original.iter().position(|b| *b == 10).unwrap() + 1].to_vec();
    // Nor does a roll begin beside a row being staged.
    let staged = Memory::default();
    for name in [ACTIVE, PENDING] {
        let bytes = original.clone();
        staged.files.borrow_mut().insert(name.into(), bytes);
    }
    let before = staged.files.borrow().clone();
    assert!(reserve(&staged, Some(&original), SEGMENT, |_, _| Ok(())).is_err());
    assert_eq!(*staged.files.borrow(), before);
    for left in 1..=4 {
        let mut files = complete.clone();
        for name in &roll[left..] {
            files.remove(name);
        }
        for name in &roll[..left - 1] {
            let mut changed = files.clone();
            changed.get_mut(name).unwrap()[0] ^= 1;
            refused(&format!("{left}: changed {name}"), changed);
            let mut short = files.clone();
            short.get_mut(name).unwrap().pop();
            refused(&format!("{left}: short {name}"), short);
            let mut missing = files.clone();
            missing.remove(name);
            refused(&format!("{left}: missing {name}"), missing);
        }
        let last = &roll[left - 1];
        let mut long = files.clone();
        long.get_mut(last).unwrap().push(0);
        refused(&format!("{left}: long {last}"), long);
        let mut other = files.clone();
        other.get_mut(last).unwrap().fill(0);
        let b = Memory {
            files: RefCell::new(other),
            ..Memory::default()
        };
        let view = active(Some(original.clone())).unwrap();
        recover(&b, view, |_, _| Ok(())).unwrap();
        for (stage, bytes) in [("empty", vec![]), ("row", original.clone())] {
            let mut staged = files.clone();
            staged.insert(PENDING.into(), bytes);
            refused(&format!("{left}: {stage} stage"), staged);
        }
        for (case, name) in [("next", name("segment", 2)), ("other", "other".into())] {
            let mut added = files.clone();
            added.insert(name, vec![]);
            refused(&format!("{left}: {case}"), added);
        }
        for (case, tail) in [("unsettled", Some(&prepared)), ("no rows", None)] {
            let mut files = files.clone();
            files.remove(ACTIVE);
            files.extend(tail.map(|tail| (ACTIVE.into(), tail.clone())));
            files.insert(roll[0].clone(), tail.cloned().unwrap_or_default());
            refused(&format!("{left}: {case}"), files);
        }
    }
}
/// The order of the files is the only thing `left_files` accepts, beside
/// the stage alone.
#[test]
fn only_a_prefix_of_the_files_of_a_roll_counts() {
    for bits in 0..16u8 {
        let present = core::array::from_fn(|i| bits >> i & 1 == 1);
        let left = match bits {
            0 => Some(Left::Nothing),
            1 => Some(Left::Roll(1)),
            3 => Some(Left::Roll(2)),
            7 => Some(Left::Roll(3)),
            15 => Some(Left::Roll(4)),
            8 => Some(Left::Compaction),
            _ => None,
        };
        assert_eq!(left_files(present).ok(), left, "{bits:04b}");
    }
}
/// The files of one state of the v2 vectors, by the names a `Backend` uses.
fn files_of(v: &Value, files: &Value) -> BTreeMap<String, Vec<u8>> {
    let files = files.as_object().unwrap().iter();
    files
        .map(|(name, parts)| {
            let mut parts = parts
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p.as_str().unwrap());
            let mut bytes = parts.next().unwrap().as_bytes().to_vec();
            for row in parts {
                bytes.extend(v["rows"][row].as_str().unwrap().as_bytes());
                bytes.push(b'\n');
            }
            let name = name.strip_prefix("thermal-history/").unwrap_or(name);
            (name.to_owned(), bytes)
        })
        .collect()
}
fn holding(files: &BTreeMap<String, Vec<u8>>) -> Memory {
    Memory {
        files: RefCell::new(files.clone()),
        ..Memory::default()
    }
}
fn read_view(b: &Memory) -> io::Result<View> {
    active(b.read(ACTIVE, SEGMENT + 2048)?)
}
fn v2() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../tools/openblade-windows-host/tests/data/thermal-history-v2.json"
    ))
    .unwrap()
}
/// The cases of `key` that this build admits rows of.
fn admitted<'a>(v: &'a Value, key: &str) -> Vec<&'a Value> {
    let cases = v[key].as_array().unwrap().iter();
    cases
        .filter(|case| cfg!(feature = "hyperboost") || case.get("hyperBoost").is_none())
        .collect()
}
/// The managed reader consumes the same vectors
/// (`NativeThermalHistoryV2Tests`): every history with a v2 record that
/// both accept, and the ones that break one rule each.
#[test]
fn v2_histories_match_the_managed_reader() {
    let v = v2();
    let mut refused = 0;
    for case in admitted(&v, "histories") {
        let b = holding(&files_of(&v, &case["files"]));
        let read = read_view(&b).and_then(|view| inspect(&b, &view, |_, _| Ok(())).map(|()| view));
        if case["accepted"] == false {
            assert!(read.is_err(), "{}", case["name"]);
            refused += 1;
            continue;
        }
        let view = read.unwrap_or_else(|error| std::panic!("{}: {error}", case["name"]));
        assert_eq!(view.dropped.requests, case["dropped"], "{}", case["name"]);
        assert_eq!(rows_in(&view.tail), case["rows"], "{}", case["name"]);
        // What was read is what a writer writes.
        let sealed = Sealed::authenticate(&b, view.sequence, |_, _| Ok(())).unwrap();
        let physical = sealed.active(&view.dropped, &view.tail);
        assert_eq!(view.physical, Some(physical), "{}", case["name"]);
    }
    assert!(refused > 40, "{refused}");
}
fn rows_in(bytes: &[u8]) -> usize {
    bytes.iter().filter(|b| **b == b'\n').count()
}
/// The change that a case of the vectors describes.
fn change(case: &Value) -> Change {
    if case["kind"] == "roll" {
        Change::Split
    } else {
        Change::Compaction
    }
}
/// It, begun on the files before it.
fn begin(b: &Memory, case: &Value) -> io::Result<Sealed> {
    let view = read_view(b)?;
    let sealed = authenticated(b, &view, &mut |_, _| Ok(()))?;
    Roll::of(change(case), &sealed, &view, |_, _| Ok(()))?.finish(b, &view)
}
/// Each split roll and compaction leaves the files the vectors say, with
/// the same live owners, and every state a cut one leaves is finished to
/// the same files from the old journal alone, also where the finishing is
/// cut again.
#[test]
fn v2_operations_match_the_managed_reader_at_every_cut() {
    let v = v2();
    let operations = admitted(&v, "operations");
    assert!(operations.len() > 20);
    for case in operations {
        let name = &case["name"];
        let (before, after) = (files_of(&v, &case["before"]), files_of(&v, &case["after"]));
        let whole = holding(&before);
        begin(&whole, case).unwrap_or_else(|error| std::panic!("{name}: {error}"));
        assert_eq!(*whole.files.borrow(), after, "{name}");
        let live = |b: &Memory| {
            let view = read_view(b).unwrap();
            inspect(b, &view, |_, _| Ok(())).unwrap();
            rows_with_owners(&view.tail, |_, _| Ok(()))
                .unwrap()
                .2
                .bytes()
                .unwrap()
        };
        assert_eq!(live(&holding(&before)), live(&whole), "{name}");
        let cuts = whole.step.get();
        assert_eq!(cuts, if case["kind"] == "roll" { CUTS } else { 5 });
        for cut in 1..=cuts {
            for again in [0, cut / 2 + 1, cuts] {
                let b = holding(&before);
                b.cut.set(cut);
                assert!(begin(&b, case).is_err());
                b.step.set(0);
                b.cut.set(again);
                let own = || recover_as(&b, read_view(&b)?, change(case), |_, _| Ok(()));
                let _ = own();
                b.cut.set(0);
                let view = own().unwrap();
                inspect(&b, &view, |_, _| Ok(())).unwrap();
                let nothing = cut == 1;
                let files = if nothing { &before } else { &after };
                assert_eq!(*b.files.borrow(), *files, "{name}: {cut} {again}");
            }
        }
    }
}
type Files = BTreeMap<String, Vec<u8>>;
/// The files an operation leaves up to each one, for a case of the vectors:
/// their names in order, the last file of each state being complete.
fn states(v: &Value, case: &Value) -> Vec<(Vec<String>, Files)> {
    let (before, mut after) = (files_of(v, &case["before"]), files_of(v, &case["after"]));
    let stage = after.remove(ACTIVE).unwrap();
    let new = after
        .into_iter()
        .filter(|(name, _)| !before.contains_key(name));
    let mut new: Vec<_> = new.collect();
    new.sort_by_key(|(name, _)| KINDS.iter().position(|kind| name.starts_with(kind)));
    new.push((STAGING.into(), stage));
    (1..=new.len())
        .map(|left| {
            let mut files = before.clone();
            files.extend(new[..left].iter().cloned());
            (
                new[..left].iter().map(|(name, _)| name.clone()).collect(),
                files,
            )
        })
        .collect()
}
/// A full roll that seals something live is finished as one from every cut, also
/// where its segment is still so short that a split roll leaves it too: a split
/// one would make less room, with a record that nothing may write yet.
#[test]
fn a_full_roll_over_something_live_is_finished_as_one() {
    let v = v2();
    for case in admitted(&v, "full") {
        let name = &case["name"];
        let (before, after) = (files_of(&v, &case["before"]), files_of(&v, &case["after"]));
        let b = holding(&before);
        let view = read_view(&b).unwrap();
        let sealed = authenticated(&b, &view, &mut |_, _| Ok(())).unwrap();
        super::reserve(&b, &view, &sealed, SEGMENT, |_, _| Ok(())).unwrap();
        assert_eq!(*b.files.borrow(), after, "{name}");
        for (names, mut files) in states(&v, case) {
            let last = names.last().unwrap();
            for cut in [0, 1, files[last].len() - 1, files[last].len()] {
                files.get_mut(last).unwrap().truncate(cut);
                let b = holding(&files);
                let view = recover(&b, read_view(&b).unwrap(), |_, _| Ok(())).unwrap();
                inspect(&b, &view, |_, _| Ok(())).unwrap();
                assert_eq!(*b.files.borrow(), after, "{name}: {names:?} {cut}");
                files = states(&v, case).swap_remove(names.len() - 1).1;
            }
        }
    }
}
/// Files that no cut of the journal's own operation leaves refuse, and
/// nothing is written.
#[test]
fn files_that_no_cut_of_a_v2_operation_leaves_are_refused() {
    let v = v2();
    let refused = |case: &Value, what: &str, files: &BTreeMap<String, Vec<u8>>| {
        let b = holding(files);
        let view = read_view(&b).unwrap();
        let sealed = authenticated(&b, &view, &mut |_, _| Ok(())).unwrap();
        if let Ok(left) = b.namespace(view.sequence) {
            let read = Roll::explained(&b, &view, &sealed, left, |_, _| Ok(()));
            assert!(read.is_err(), "{}: {what}", case["name"]);
            for own in [Change::Full, Change::Split, Change::Compaction] {
                let own = Roll::unfinished(&b, &view, &sealed, left, own, |_, _| Ok(()));
                assert!(own.is_err(), "{}: {what}", case["name"]);
            }
        }
        assert_eq!(*b.files.borrow(), *files, "{}: {what}", case["name"]);
    };
    for case in admitted(&v, "operations") {
        let view = read_view(&holding(&files_of(&v, &case["before"]))).unwrap();
        let owners = rows_with_owners(&view.tail, |_, _| Ok(())).unwrap().2;
        let fans = owners.fan.is_some();
        for (names, files) in states(&v, case) {
            let (last, whole) = names.split_last().unwrap();
            let mut any = files.clone();
            any.get_mut(last).unwrap().fill(0);
            let b = holding(&any);
            let own = recover_as(&b, read_view(&b).unwrap(), change(case), |_, _| Ok(()));
            own.unwrap();
            assert_eq!(*b.files.borrow(), files_of(&v, &case["after"]));
            // The files of one change are not another's to finish, except that a
            // short segment is any roll's where nothing holds the fans, and that a
            // split roll which carries nothing is the full one.
            let after = read_view(&holding(&files_of(&v, &case["after"]))).unwrap();
            let carries = !after.tail.is_empty();
            for other in [Change::Full, Change::Split, Change::Compaction] {
                let b = holding(&files);
                let left = b.namespace(view.sequence).unwrap();
                let sealed = authenticated(&b, &view, &mut |_, _| Ok(())).unwrap();
                let own = Roll::unfinished(&b, &view, &sealed, left, other, |_, _| Ok(()));
                let either = !carries || left == Left::Roll(1) && !fans;
                let full = left != Left::Compaction && other == Change::Full && either;
                assert_eq!(own.is_ok(), other == change(case) || full, "{other:?}");
            }
            let mut long = files.clone();
            let file = long.get_mut(last).unwrap();
            file.push(0);
            // Up to the whole journal it may be the segment of a full roll,
            // which only held fans refuse.
            if names.len() == 1 && *last != STAGING && !fans {
                file.resize(view.tail.len() + 1, 0);
            }
            refused(case, "a longer last file", &long);
            let mut staged = files.clone();
            staged.insert(PENDING.into(), Vec::new());
            refused(case, "a row's stage", &staged);
            for name in whole {
                let mut changed = files.clone();
                *changed.get_mut(name).unwrap().last_mut().unwrap() ^= 1;
                refused(case, "a changed file", &changed);
                let mut missing = files.clone();
                missing.remove(name);
                refused(case, "a missing file", &missing);
            }
        }
    }
    for case in admitted(&v, "idle") {
        let mut files = files_of(&v, &case["before"]);
        let view = read_view(&holding(&files)).unwrap();
        let file = if case["kind"] == "roll" {
            name("segment", view.sequence + 1)
        } else {
            STAGING.into()
        };
        assert!(begin(&holding(&files), case).is_err());
        files.insert(file, Vec::new());
        refused(case, "a file beside it", &files);
    }
}
/// `make_room` for `needed` bytes after the tail of `b`, once.
fn room(b: &Memory, want: Room) -> io::Result<Option<Vec<u8>>> {
    let view = read_view(b)?;
    let sealed = authenticated(b, &view, &mut |_, _| Ok(()))?;
    Ok(make_room(b, &view, &sealed, want, |_, _| Ok(()))?.map(|(_, tail)| tail))
}
/// The room asked for picks the change: nothing while it is there, else the
/// compaction where that is enough, and else the split roll. The writer
/// leaves the files of the vectors, so what the managed reader accepts after
/// a cut of them it accepts after a cut of the writer.
#[test]
fn room_beside_something_live_takes_the_change_that_makes_it() {
    let v = v2();
    let mut changed = [0; 2];
    let mut compacted_first = 0;
    for case in admitted(&v, "operations") {
        let name = &case["name"];
        let (before, after) = (files_of(&v, &case["before"]), files_of(&v, &case["after"]));
        let length = |b: &Memory| read_view(b).unwrap().tail.len();
        let b = holding(&before);
        let old = read_view(&b).unwrap().tail;
        assert_eq!(room(&b, Room::Beside(SEGMENT - old.len())).unwrap(), None);
        assert_eq!(room(&b, Room::Tidy).unwrap(), None, "{name}: too little");
        let want = Room::Beside(SEGMENT - length(&holding(&after)));
        let tail = room(&b, want).unwrap();
        if length(&holding(&after)) == 0 {
            // Nothing is live, and `reserve` rolls.
            assert_eq!((tail, &*b.files.borrow()), (None, &before), "{name}");
            assert!(made(&old, want).unwrap().is_empty());
            continue;
        }
        if case["kind"] == "roll" && read_view(&b).unwrap().sequence == 0 {
            // Its replaced steps free as much, and that seals nothing.
            assert!(read_view(&b).unwrap().dropped.any(), "{name}");
            compacted_first += 1;
            continue;
        }
        assert_eq!(*b.files.borrow(), after, "{name}");
        assert_eq!(tail, Some(read_view(&b).unwrap().tail), "{name}");
        assert_eq!(made(&old, want).unwrap(), [tail.unwrap()], "{name}");
        let roll = usize::from(case["kind"] == "roll");
        changed[roll] += 1;
        for cut in 1..=b.step.get() {
            let b = holding(&before);
            b.cut.set(cut);
            assert!(room(&b, want).is_err());
            b.cut.set(0);
            let own = recover_as(&b, read_view(&b).unwrap(), change(case), |_, _| Ok(()));
            let view = own.unwrap();
            let files = if cut == 1 { &before } else { &after };
            assert_eq!(*b.files.borrow(), *files, "{name}: {cut}");
            assert!(view.tail == old || made(&old, want).unwrap() == [view.tail]);
        }
        let staged = holding(&before);
        let stage = (PENDING.to_owned(), vec![1]);
        staged.files.borrow_mut().extend([stage]);
        assert!(room(&staged, want).is_err(), "{name}: a row's stage");
        assert_eq!(staged.files.borrow().len(), before.len() + 1);
    }
    assert!(changed[0] > 10 && changed[1] > 5, "{changed:?}");
    assert_eq!(compacted_first, 1);
    // Neither alone is enough: the compaction, and then the roll.
    let both = admitted(&v, "operations").into_iter();
    let more = Room::Beside(SEGMENT);
    let mut both = both.filter(|case| {
        let b = holding(&files_of(&v, &case["before"]));
        made(&read_view(&b).unwrap().tail, more).unwrap().len() == 2
    });
    let case = both.next().expect("rows for both changes");
    let b = holding(&files_of(&v, &case["before"]));
    let old = read_view(&b).unwrap().tail;
    let tails = [(); 2].map(|()| room(&b, more).unwrap().unwrap());
    assert_eq!(tails.to_vec(), made(&old, more).unwrap());
    let view = read_view(&b).unwrap();
    assert!(view.sequence > 0 && view.tail == tails[1] && !view.dropped.any());
    inspect(&b, &view, |_, _| Ok(())).unwrap();
    assert_eq!(room(&b, more).unwrap(), None, "nothing is left to change");
}
/// Where nothing helps, nothing is written and nothing is refused: what
/// does not fit is `reserve`'s to refuse.
#[test]
fn a_journal_that_no_change_helps_stays_as_it_is() {
    let v = v2();
    for case in admitted(&v, "idle") {
        let before = files_of(&v, &case["before"]);
        let b = holding(&before);
        let done = room(&b, Room::Beside(SEGMENT));
        let unsettled = case["name"].as_str().unwrap().contains("unsettled");
        // The other of the two changes may still help it.
        let other = matches!(&done, Ok(Some(_)));
        assert_eq!(done.is_err(), unsettled, "{}", case["name"]);
        assert!(other || *b.files.borrow() == before, "{}", case["name"]);
    }
    assert_eq!(
        room(&Memory::default(), Room::Beside(SEGMENT)).unwrap(),
        None
    );
}
/// A request that nothing live stands beside, or that ends what is live,
/// rolls the whole journal with v1 records, and held fans refuse that.
#[test]
fn a_reservation_writes_no_v2_record() {
    let v = v2();
    for case in admitted(&v, "operations") {
        let before = files_of(&v, &case["before"]);
        let b = holding(&before);
        let view = read_view(&b).unwrap();
        let sealed = authenticated(&b, &view, &mut |_, _| Ok(())).unwrap();
        let owners = rows_with_owners(&view.tail, |_, _| Ok(())).unwrap().2;
        let done = super::reserve(&b, &view, &sealed, SEGMENT, |_, _| Ok(()));
        assert_eq!(done.is_err(), owners.fan.is_some(), "{}", case["name"]);
        if owners.fan.is_some() {
            assert!(known_capacity_refusal(&done.err().unwrap()));
            assert_eq!(*b.files.borrow(), before);
        }
    }
}
#[test]
fn unresolved_foreign_missing_and_oversized_capacity_remain_fenced() {
    let v = vector();
    let original = v["segment"].as_str().unwrap().as_bytes().to_vec();
    let b = Memory::default();
    b.files.borrow_mut().insert(ACTIVE.into(), original.clone());
    let before = b.files.borrow().clone();
    assert!(reserve(&b, Some(&original), SEGMENT + 1, |_, _| Ok(())).is_err());
    assert_eq!(*b.files.borrow(), before);
    assert!(reserve(&b, Some(&original), SEGMENT, |_, _| Err(deny())).is_err());
    assert_eq!(*b.files.borrow(), before);
    reserve(&b, Some(&original), SEGMENT, |_, _| Ok(())).unwrap();
    let mut crossed = active(b.read(ACTIVE, SEGMENT + 2048).unwrap()).unwrap();
    crossed.tail = original.clone();
    assert!(
        inspect(&b, &crossed, |_, _| Ok(())).is_err(),
        "same request cannot restart at a segment boundary"
    );
    for kind in ["segment", "checkpoint", "roll"] {
        let file = b.files.borrow_mut().remove(&name(kind, 1)).unwrap();
        let view = active(b.read(ACTIVE, SEGMENT + 2048).unwrap()).unwrap();
        assert!(inspect(&b, &view, |_, _| Ok(())).is_err());
        b.files.borrow_mut().insert(name(kind, 1), file);
    }
    b.files.borrow_mut().insert("foreign.bin".into(), vec![1]);
    let view = active(b.read(ACTIVE, SEGMENT + 2048).unwrap()).unwrap();
    assert!(inspect(&b, &view, |_, _| Ok(())).is_err());
    let prepared = original[..original.iter().position(|b| *b == 10).unwrap() + 1].to_vec();
    let b = Memory::default();
    b.files.borrow_mut().insert(ACTIVE.into(), prepared.clone());
    assert!(reserve(&b, Some(&prepared), SEGMENT, |_, _| Ok(())).is_err());
    assert_eq!(b.files.borrow().len(), 1);
}
#[test]
fn battery_correction_complete_rehashed_vectors_agree_for_active_and_archived_history() {
    let v: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../tools/openblade-windows-host/tests/data/battery-history-v1.json"
    ))
    .unwrap();
    for case in v["corrections"].as_array().unwrap() {
        let raw = case["journal"].as_str().unwrap().as_bytes();
        let valid = case["valid"].as_bool().unwrap();
        assert_eq!(digest(raw), case["sha256"].as_str().unwrap());
        for rolled in [false, true] {
            let raw = if rolled {
                case["archivedJournal"].as_str().unwrap().as_bytes()
            } else {
                raw
            };
            let b = Memory::default();
            let physical = if rolled {
                let cp = Checkpoint {
                    sequence: 1,
                    previous: "0".repeat(64),
                    segment: digest(raw),
                    length: raw.len() as u64,
                    records: raw.iter().filter(|&&c| c == b'\n').count() as u64,
                    dropped: Dropped::default(),
                }
                .bytes();
                let empty = envelope(1, &digest(&cp), &[]);
                let roll = lines(
                    "OpenBlade.ThermalRoll.v1",
                    &[digest(raw), digest(&empty), digest(&cp), CONTRACT.into()],
                );
                for (n, bytes) in [
                    ("segment", raw.to_vec()),
                    ("checkpoint", cp.clone()),
                    ("roll", roll),
                ] {
                    b.files.borrow_mut().insert(name(n, 1), bytes);
                }
                empty
            } else {
                raw.to_vec()
            };
            b.files.borrow_mut().insert(ACTIVE.into(), physical.clone());
            let before = b.files.borrow().clone();
            let view = active(Some(physical)).unwrap();
            let result = inspect(&b, &view, |e, _| {
                assert_eq!(e.owner, "7".repeat(64));
                Ok(())
            });
            assert_eq!(result.is_ok(), valid, "{} rolled={rolled}", case["name"]);
            assert_eq!(
                *b.files.borrow(),
                before,
                "rejection must not rewrite history"
            );
        }
    }
}
#[test]
fn battery_correction_completed_terminals_roll_and_recover_without_settling_pending_or_owned_rows()
{
    let v: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../tools/openblade-windows-host/tests/data/battery-history-v1.json"
    ))
    .unwrap();
    let confirmed = v["standalone"].as_str().unwrap().as_bytes().to_vec();
    let mut entry: Entry =
        serde_json::from_slice(confirmed.split(|b| *b == b'\n').next().unwrap()).unwrap();
    let battery = entry.battery.as_mut().unwrap();
    battery.baseline = battery.target;
    entry.intent = battery.hash().unwrap();
    let mut unchanged = Vec::new();
    for progress in [0, 63] {
        entry.progress = progress;
        unchanged.extend(serde_json::to_vec(&entry).unwrap());
        unchanged.push(b'\n');
    }
    for raw in [&confirmed, &unchanged] {
        assert!(handback_complete(raw).unwrap());
        for interrupted in [false, true] {
            let b = Memory::default();
            b.files.borrow_mut().insert(ACTIVE.into(), raw.to_vec());
            if interrupted {
                b.cut.set(12);
            }
            let result = reserve(&b, Some(raw), SEGMENT, |_, _| Ok(()));
            if interrupted {
                assert!(result.is_err());
                assert_eq!(b.files.borrow().get(ACTIVE).unwrap(), raw);
                b.cut.set(0);
                let view = recover(&b, active(Some(raw.to_vec())).unwrap(), |_, _| Ok(())).unwrap();
                inspect(&b, &view, |_, _| Ok(())).unwrap();
            } else {
                assert!(result.unwrap().is_empty());
                inspect(
                    &b,
                    &active(b.read(ACTIVE, SEGMENT + 2048).unwrap()).unwrap(),
                    |_, _| Ok(()),
                )
                .unwrap();
            }
            assert_eq!(b.files.borrow().get(&name("segment", 1)).unwrap(), raw);
            let cp =
                Checkpoint::parse(b.files.borrow().get(&name("checkpoint", 1)).unwrap()).unwrap();
            assert_eq!(cp.segment, digest(raw));
            assert_eq!(cp.length, raw.len() as u64);
            assert_eq!(
                b.files.borrow().get(ACTIVE).unwrap(),
                &envelope(1, &digest(&cp.bytes()), &[])
            );
        }
    }
    let owned = v["interleaved"]
        .as_str()
        .unwrap()
        .lines()
        .take_while(|line| !line.contains("\"battery\":"))
        .map(|line| format!("{line}\n"))
        .collect::<String>()
        .into_bytes();
    for raw in [
        confirmed
            .split_inclusive(|b| *b == b'\n')
            .take(2)
            .flatten()
            .copied()
            .collect::<Vec<_>>(),
        confirmed
            .split_inclusive(|b| *b == b'\n')
            .take(3)
            .flatten()
            .copied()
            .collect(),
        owned,
    ] {
        let b = Memory::default();
        b.files.borrow_mut().insert(ACTIVE.into(), raw.clone());
        assert!(reserve(&b, Some(&raw), SEGMENT, |_, _| Ok(())).is_err());
        assert_eq!(b.files.borrow().len(), 1);
        assert_eq!(b.files.borrow().get(ACTIVE).unwrap(), &raw);
        let cp = Checkpoint {
            sequence: 1,
            previous: "0".repeat(64),
            segment: digest(&raw),
            length: raw.len() as u64,
            records: raw.iter().filter(|&&c| c == b'\n').count() as u64,
            dropped: Dropped::default(),
        }
        .bytes();
        let empty = envelope(1, &digest(&cp), &[]);
        let intent = lines(
            "OpenBlade.ThermalRoll.v1",
            &[digest(&raw), digest(&empty), digest(&cp), CONTRACT.into()],
        );
        for (n, bytes) in [
            ("segment", raw.clone()),
            ("checkpoint", cp),
            ("roll", intent),
        ] {
            b.files.borrow_mut().insert(name(n, 1), bytes);
        }
        let before = b.files.borrow().clone();
        assert!(recover(&b, active(Some(raw)).unwrap(), |_, _| Ok(())).is_err());
        assert!(inspect(&b, &active(Some(empty)).unwrap(), |_, _| Ok(())).is_err());
        assert_eq!(*b.files.borrow(), before);
    }
}
/// A capacity refusal stays known, whether or not it names a reason.
#[test]
fn a_capacity_refusal_with_a_reason_is_still_known() {
    let plain = capacity_refusal();
    assert!(known_capacity_refusal(&plain));
    assert_eq!(capacity_reason(&plain), None);
    let because = capacity_refusal_because("Turn it off first.");
    assert!(known_capacity_refusal(&because));
    assert_eq!(capacity_reason(&because), Some("Turn it off first."));
    assert_eq!(because.to_string(), "Turn it off first.");
    let other = io::Error::from(io::ErrorKind::StorageFull);
    assert!(!known_capacity_refusal(&other));
    assert_eq!(capacity_reason(&other), None);
}

/// Native ownership of HyperBoost is the history's: a settled HyperBoost
/// entry with no later confirmed exit or HyperBoost retirement.
#[cfg(feature = "hyperboost")]
#[test]
fn hyperboost_ownership_follows_settled_performance_rows() {
    use crate::thermal_mutation::{HYPERBOOST, Preset};
    let balanced = crate::thermal_mutation::Destination::Preset(Preset::Balanced).wire();
    let battery = crate::thermal_mutation::Destination::Preset(Preset::BatterySaver).wire();
    let mut next = 0u32;
    let mut request = |destination: i32, progress: &[u8]| {
        next += 1;
        let mut bytes = Vec::new();
        for &progress in progress {
            let entry = Entry {
                tfc: None,
                battery: None,
                fan: None,
                request: format!("00000000-0000-4000-8000-{next:012}"),
                owner: "a".repeat(64),
                user_sid: "S-1-5-21-1-2-3-1001".into(),
                caller_pid: 7,
                session: 1,
                requested: None,
                destination,
                intent: digest(b"null"),
                progress,
                reconciled: None,
            };
            bytes.extend(serde_json::to_vec(&entry).unwrap());
            bytes.push(b'\n');
        }
        bytes
    };
    let entered = request(HYPERBOOST, &[0, 1, 2, 3, 4, 5]);
    let owned = |parts: &[&[u8]]| hyperboost_owned(&parts.concat()).unwrap();
    assert!(!owned(&[]));
    assert!(owned(&[&entered]));
    // A confirmed exit, direct or through the restore chain, ends it.
    assert!(!owned(&[&entered, &request(balanced, &[0, 1, 2, 3, 4, 5])]));
    assert!(!owned(&[
        &entered,
        &request(battery, &[0, 80, 81, 82, 83, 1, 2, 3, 4, 5])
    ]));
    // So does the read-only settlement of an exit firmware already made.
    assert!(!owned(&[&entered, &request(HYPERBOOST, &[0, 6])]));
    // A retired exit and an unsettled one leave it owned.
    assert!(owned(&[&entered, &request(balanced, &[0, 6])]));
    assert!(owned(&[&entered, &request(balanced, &[0, 1, 2])]));
    // An entry that did not settle, or settled unsubmitted, owns nothing.
    assert!(!owned(&[&request(HYPERBOOST, &[0, 1, 2])]));
    assert!(!owned(&[&request(HYPERBOOST, &[0, 6])]));
    // An entry after an exit owns again, and that entry is the owner.
    let again = [
        entered.clone(),
        request(balanced, &[0, 1, 2, 3, 4, 5]),
        request(HYPERBOOST, &[0, 1, 2, 3, 4, 5]),
    ]
    .concat();
    assert!(hyperboost_owned(&again).unwrap());
    let first = hyperboost_owner(&entered).unwrap().unwrap();
    let second = hyperboost_owner(&again).unwrap().unwrap();
    assert_eq!((second.destination, second.progress), (HYPERBOOST, 5));
    assert_ne!(second.request, first.request);
    assert!(hyperboost_owner(&[]).unwrap().is_none());
    // Rows that do not validate are refused, never read as unowned.
    let mut broken = entered.clone();
    broken.pop();
    assert!(hyperboost_owned(&broken).is_err());
}
/// The request order holds across a sealed boundary too: a segment that
/// begins with the request the one before it ended with is refused, with
/// every digest right.
#[test]
fn a_segment_must_continue_the_rows_of_the_one_before_it() {
    let segment = vector()["segment"].as_str().unwrap().as_bytes().to_vec();
    let mut last = segment
        .split_inclusive(|b| *b == b'\n')
        .next_back()
        .and_then(|row| serde_json::from_slice::<Entry>(row).ok())
        .unwrap();
    let mut request = |id: &str| {
        last.request = id.into();
        (0..=5)
            .flat_map(|progress| {
                last.progress = progress;
                let mut row = serde_json::to_vec(&last).unwrap();
                row.push(b'\n');
                row
            })
            .collect::<Vec<_>>()
    };
    let (first, second) = (
        request("00000000-0000-4000-8000-000000000001"),
        request("00000000-0000-4000-8000-000000000002"),
    );
    for (next, accepted) in [(&second, true), (&first, false)] {
        let b = Memory::default();
        let mut head = "0".repeat(64);
        let mut old = first.clone();
        for (sequence, segment) in [(1, &first), (2, next)] {
            let checkpoint = Checkpoint {
                sequence,
                previous: head.clone(),
                segment: digest(segment),
                length: segment.len() as u64,
                records: 6,
                dropped: Dropped::default(),
            }
            .bytes();
            if sequence > 1 {
                old = envelope(sequence - 1, &head, segment);
            }
            head = digest(&checkpoint);
            let empty = envelope(sequence, &head, &[]);
            let roll = lines(
                "OpenBlade.ThermalRoll.v1",
                &[digest(&old), digest(&empty), head.clone(), CONTRACT.into()],
            );
            let mut files = b.files.borrow_mut();
            files.insert(name("segment", sequence), segment.clone());
            files.insert(name("checkpoint", sequence), checkpoint);
            files.insert(name("roll", sequence), roll);
        }
        let view = active(Some(envelope(2, &head, &[]))).unwrap();
        assert_eq!(recover(&b, view, |_, _| Ok(())).is_ok(), accepted);
    }
}
/// The roll and the active head are derived from whatever checkpoint the
/// files hold, so only the checkpoint's own fields can contradict the
/// segment it describes.
#[test]
fn a_consistently_rehashed_checkpoint_must_still_describe_its_segment() {
    let segment = vector()["segment"].as_str().unwrap().as_bytes().to_vec();
    let records = segment.iter().filter(|b| **b == b'\n').count() as u64;
    let genuine = Checkpoint {
        sequence: 1,
        previous: "0".repeat(64),
        segment: digest(&segment),
        length: segment.len() as u64,
        records,
        dropped: Dropped::default(),
    };
    type Forge = fn(&mut Checkpoint);
    let cases: [(&str, Forge); 6] = [
        ("genuine", |_| ()),
        ("sequence", |c| c.sequence = 2),
        ("previous", |c| c.previous = digest(b"other")),
        ("segment", |c| c.segment = digest(b"other")),
        ("length", |c| c.length += 1),
        ("records", |c| c.records += 1),
    ];
    for (field, forge) in cases {
        let mut checkpoint = genuine.clone();
        forge(&mut checkpoint);
        let checkpoint = checkpoint.bytes();
        let head = digest(&checkpoint);
        let empty = envelope(1, &head, &[]);
        let roll = lines(
            "OpenBlade.ThermalRoll.v1",
            &[
                digest(&segment),
                digest(&empty),
                head.clone(),
                CONTRACT.into(),
            ],
        );
        let b = Memory::default();
        for (name, bytes) in [
            (name("checkpoint", 1), checkpoint),
            (name("segment", 1), segment.clone()),
            (name("roll", 1), roll),
        ] {
            b.files.borrow_mut().insert(name, bytes);
        }
        // As a new process reads it, published and interrupted.
        for (physical, sequence) in [(empty, 1), (segment.clone(), 0)] {
            b.files.borrow_mut().insert(ACTIVE.into(), physical.clone());
            let view = active(Some(physical)).unwrap();
            assert_eq!(view.sequence, sequence);
            let recovered = recover(&b, view, |_, _| Ok(()));
            assert_eq!(recovered.is_ok(), field == "genuine", "{field} {sequence}");
        }
    }
}
