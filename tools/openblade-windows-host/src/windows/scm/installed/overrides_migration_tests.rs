//! The override document's migration when the store opens: every managed
//! vector against the in-memory store, then a failure at each write and the
//! files a crash leaves between them. `real` repeats one on real files.
use super::*;
use crate::installed::readiness::thermal_mutation;
use openblade_domain::profile_set::json::Json;

const VECTORS: &str = include_str!("../../../../tests/data/override-migration-vectors.json");
/// The document of the failure tests, and the one managed writes for it.
const SOURCE: &str = "schema 2 custom settings with clock offsets";
/// Documents managed rewrites when it loads them and this store reads as they
/// are: the next save writes the current schema.
const LEFT: [&str; 2] = [
    "schema 9 nothing selected",
    "schema 11 clock offsets in the custom settings",
];
/// Fan Stop is no fan mode a user can save, so this store refuses it at every
/// schema.
const STOP: &str = "schema 1 Stop fans";

struct Case {
    name: String,
    stored: Vec<u8>,
    outcome: String,
    document: Option<Vec<u8>>,
}

fn cases() -> Vec<Case> {
    let root = json::parse(VECTORS.as_bytes()).unwrap();
    let Some(Json::Array(cases)) = root.member("cases") else {
        panic!("the cases are an array");
    };
    cases
        .iter()
        .map(|case| {
            let text = |json: &Json, name: &str| {
                json.member(name)
                    .map(|value| value.text().unwrap().to_owned())
            };
            let expect = case.member("expect").unwrap();
            Case {
                name: text(case, "name").unwrap(),
                stored: text(case, "text").map_or_else(
                    || json::write(case.member("document").unwrap(), false),
                    String::into_bytes,
                ),
                outcome: text(expect, "outcome").unwrap(),
                document: text(expect, "document").map(String::into_bytes),
            }
        })
        .collect()
}

fn source() -> (Vec<u8>, Vec<u8>) {
    let case = cases()
        .into_iter()
        .find(|case| case.name == SOURCE)
        .unwrap();
    (case.stored, case.document.unwrap())
}

fn holding(documents: &[(&str, &[u8])]) -> Model {
    let model = Model::committed();
    for (name, bytes) in documents {
        model
            .bytes
            .lock()
            .unwrap()
            .insert((*name).into(), bytes.to_vec());
    }
    model
}

fn open(model: &Model) -> io::Result<Arc<Storage>> {
    Storage::open(Box::new(model.clone()), SID)
}

fn backup(prior: &[u8]) -> String {
    let digest = sha256(prior).to_ascii_lowercase();
    format!("{OVERRIDES}.migration-{}.backup", &digest[..32])
}

#[test]
fn every_managed_override_document_opens_as_managed_leaves_it() {
    let (mut migrated, mut refused) = (0, 0);
    for case in cases() {
        let Case { name, stored, .. } = &case;
        let model = holding(&[(OVERRIDES, stored)]);
        let mut expected = model.snapshot();
        let opened = open(&model);
        // Without lighting composed, a saved lighting override stays with
        // managed whatever its schema.
        let lighting = serde_json::from_slice::<Value>(stored)
            .is_ok_and(|document| document["overrides"]["lighting"].is_object());
        let closed = !cfg!(feature = "service-lighting-v1") && lighting;
        if case.outcome == "refused" || name == STOP || closed {
            refused += 1;
            assert!(opened.is_err(), "{name}");
        } else {
            assert!(opened.is_ok(), "{name}: {:?}", opened.err());
            if case.outcome == "migrated" && !LEFT.contains(&name.as_str()) {
                migrated += 1;
                expected.insert(OVERRIDES.into(), case.document.clone().unwrap());
            }
        }
        assert_eq!(model.snapshot(), expected, "{name}");
        if opened.is_ok() {
            let writes = model.writes.load(Ordering::Acquire);
            drop(opened);
            open(&model).unwrap();
            assert_eq!(model.writes.load(Ordering::Acquire), writes, "{name}");
        }
    }
    assert!(migrated >= 14 && refused >= 25, "{migrated} {refused}");
}

#[test]
fn the_open_serves_the_migrated_document_and_saves_over_it() {
    let (prior, _) = source();
    let model = holding(&[(OVERRIDES, &prior)]);
    let storage = open(&model).unwrap();
    let saved = storage.current_override(0).unwrap().unwrap();
    assert_eq!(saved.value, 5);
    let custom = saved.custom_performance.as_ref().unwrap();
    assert_eq!((&custom["cpu"], &custom["gpu"]), (&json!(0), &json!(1)));
    assert!(custom["gpuClockOffsets"].is_null());
    assert_eq!(
        saved.gpu_clock_tuning.as_ref().unwrap()["offsets"],
        json!({"coreMegahertz": 100, "memoryMegahertz": -200})
    );
    storage.save(None, 0).unwrap();
    assert!(storage.current_override(0).unwrap().is_none());
}

/// The original stays in place until its exact copy is stored, and the copy
/// goes only after the replacement is read back.
#[test]
fn the_original_is_copied_before_it_is_replaced() {
    let (prior, _) = source();
    let model = holding(&[(OVERRIDES, &prior)]);
    open(&model).unwrap();
    let copy = backup(&prior);
    assert_eq!(
        *model.log.lock().unwrap(),
        [
            format!("replace {copy}"),
            format!("replace {OVERRIDES}"),
            format!("remove {copy}"),
        ]
    );
}

#[test]
fn a_failed_write_leaves_the_original_or_its_copy() {
    use Fault::*;
    let (prior, intended) = source();
    for write in 0..3 {
        for fault in [Before, After, Wrong, Lost, Padded, Stranded] {
            let model = holding(&[(OVERRIDES, &prior)]);
            model.fail(write, fault);
            let opened = open(&model);
            let after = model.snapshot();
            let label = format!("{write} {fault:?}");
            if opened.is_ok() {
                assert_eq!(after[OVERRIDES], intended, "{label}");
            } else {
                assert_eq!(after[OVERRIDES], prior, "{label}");
            }
            assert!(!after.contains_key(&stage(OVERRIDES)), "{label}");
            // The next open finishes.
            model.faults.lock().unwrap().clear();
            drop(opened);
            open(&model).unwrap();
            assert_eq!(model.snapshot()[OVERRIDES], intended, "{label}");
        }
    }
    // The document is not replaced without an exact copy of it.
    for fault in [Before, After, Wrong, Lost, Padded, Stranded] {
        let model = holding(&[(OVERRIDES, &prior)]);
        model.fail(0, fault);
        assert!(open(&model).is_err(), "{fault:?}");
        let replaced = format!("replace {OVERRIDES}");
        assert!(!model.log.lock().unwrap().contains(&replaced), "{fault:?}");
    }
    // A replacement that is neither document, and that cannot be restored,
    // keeps the copy.
    for restore in [Before, Lost, Wrong] {
        let model = holding(&[(OVERRIDES, &prior)]);
        model.fail(1, Wrong);
        model.fail(2, restore);
        let refusal = open(&model).err().unwrap().to_string();
        assert!(refusal.contains("preserved beside"), "{refusal}");
        assert_eq!(model.snapshot()[&backup(&prior)], prior, "{restore:?}");
    }
}

#[test]
fn a_migration_a_crash_interrupted_is_finished() {
    let (prior, intended) = source();
    let copy = backup(&prior);
    let (copy_stage, document_stage) = (stage(&copy), stage(OVERRIDES));
    let half = &intended[..40];
    let states: [&[(&str, &[u8])]; 4] = [
        &[(OVERRIDES, &prior), (&copy_stage, half)],
        &[(OVERRIDES, &prior), (&copy, &prior)],
        &[
            (OVERRIDES, &prior),
            (&copy, &prior),
            (&document_stage, half),
        ],
        &[(OVERRIDES, &intended), (&copy, &prior)],
    ];
    for (state, files) in states.into_iter().enumerate() {
        let model = holding(files);
        open(&model).unwrap_or_else(|error| panic!("{state}: {error}"));
        let after = model.snapshot();
        assert_eq!(after[OVERRIDES], intended, "{state}");
        assert!(!after.keys().any(|name| name.ends_with(".pending")));
    }
}

/// A stage of the override document is evidence of a save unless the copy of
/// exactly the document that stands says a migration left it.
#[test]
fn any_other_stage_still_refuses_the_open() {
    let (prior, intended) = source();
    let copy = backup(&prior);
    let document_stage = stage(OVERRIDES);
    let states: [&[(&str, &[u8])]; 4] = [
        &[(&document_stage, b"{")],
        &[(OVERRIDES, &prior), (&document_stage, b"{")],
        &[
            (OVERRIDES, &prior),
            (&copy, &intended),
            (&document_stage, b"{"),
        ],
        &[
            (OVERRIDES, &intended),
            (&copy, &prior),
            (&document_stage, b"{"),
        ],
    ];
    for (state, files) in states.into_iter().enumerate() {
        let model = holding(files);
        let before = model.snapshot();
        assert!(open(&model).is_err(), "{state}");
        assert_eq!(model.snapshot(), before, "{state}");
        assert_eq!(model.writes.load(Ordering::Acquire), 0, "{state}");
    }
}

/// Everything else is admitted first: an unreadable journal, and a profile
/// migration that fails, leave the override document alone.
#[test]
fn nothing_is_migrated_unless_the_rest_of_the_store_is_admitted() {
    let (prior, intended) = source();
    let model = holding(&[(OVERRIDES, &prior), (JOURNAL, b"{")]);
    let before = model.snapshot();
    assert!(open(&model).is_err());
    assert_eq!(model.snapshot(), before);

    forget_mismatches();
    let mut files = migration::case("schema 24 committed aggregate").files;
    let profiles = migration::migrated(&files);
    files.insert(OVERRIDES.into(), prior.clone());
    let model = Model::default();
    *model.bytes.lock().unwrap() = files;
    model.fail(0, Fault::Before);
    assert!(open(&model).is_err());
    assert_eq!(model.snapshot()[OVERRIDES], prior);
    let touched = |entry: &String| entry.contains(OVERRIDES);
    assert!(!model.log.lock().unwrap().iter().any(touched));
    model.faults.lock().unwrap().clear();
    open(&model).unwrap();
    let after = model.snapshot();
    assert_eq!(after[OVERRIDES], intended);
    assert_eq!(after[NAMES[0]], profiles[NAMES[0]]);
}

/// Managed loads the overrides apart from the configuration: one it refuses
/// keeps no older overrides from being migrated and shown. Ones that can't be
/// migrated, or whose migration fails, are shown as none, and the store still
/// opens for the status that names the configuration.
#[test]
fn a_refused_configuration_keeps_its_overrides() {
    let (prior, intended) = source();
    let refused = |overrides: &[u8]| {
        let model = holding(&[(OVERRIDES, overrides), (NAMES[0], b"{}")]);
        let before = model.snapshot();
        (model, before)
    };
    let shown = |model: &Model| {
        let files = Box::new(model.clone());
        let storage = Storage::open_with(files, SID, str::eq_ignore_ascii_case).unwrap();
        assert!(storage.refused());
        let saved = storage.current_override(0).unwrap();
        saved.map(|saved| saved.value)
    };
    let (model, mut before) = refused(&prior);
    assert_eq!(shown(&model), Some(5));
    before.insert(OVERRIDES.into(), intended.clone());
    assert_eq!(model.snapshot(), before);

    let (model, before) = refused(br#"{"schemaVersion":2,"overrides":{"performance":99}}"#);
    assert_eq!(shown(&model), None);
    assert_eq!(model.snapshot(), before);

    for write in 0..2 {
        let (model, before) = refused(&prior);
        model.fail(write, Fault::Before);
        assert_eq!(shown(&model), None, "{write}");
        assert_eq!(model.snapshot(), before, "{write}");
        model.faults.lock().unwrap().clear();
        assert_eq!(shown(&model), Some(5), "{write}");
    }
}

/// Files whose first change finds that the Service lost its own custody.
struct Lost(Model);

impl Files for Lost {
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        self.0.read(name)
    }
    fn replace(&self, _: &str, _: Option<&[u8]>, _: &[u8]) -> io::Result<()> {
        Err(thermal_mutation::fatal_admission("injected custody loss"))
    }
    fn remove(&self, _: &str, _: &[u8]) -> io::Result<()> {
        unreachable!("nothing was written")
    }
}

/// A refused configuration excuses a migration that failed, and never the
/// evidence that ends the Service.
#[test]
fn a_refused_configuration_does_not_hide_a_fatal_failure() {
    let (prior, _) = source();
    let model = holding(&[(OVERRIDES, &prior), (NAMES[0], b"{}")]);
    let opened = Storage::open_with(Box::new(Lost(model)), SID, str::eq_ignore_ascii_case);
    assert!(opened.is_err_and(|error| thermal_mutation::is_fatal_admission(&error)));
}

/// Another writer that replaces the document once the open has read it.
struct Newer {
    inner: Model,
    reads: AtomicUsize,
}

impl Files for Newer {
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        let bytes = self.inner.read(name)?;
        if name == OVERRIDES && self.reads.fetch_add(1, Ordering::AcqRel) == 0 {
            let mut files = self.inner.bytes.lock().unwrap();
            files.insert(name.into(), b"newer".to_vec());
        }
        Ok(bytes)
    }
    fn replace(&self, name: &str, expected: Option<&[u8]>, bytes: &[u8]) -> io::Result<()> {
        self.inner.replace(name, expected, bytes)
    }
    fn remove(&self, name: &str, expected: &[u8]) -> io::Result<()> {
        self.inner.remove(name, expected)
    }
    fn discard_stage(&self, name: &str) -> io::Result<()> {
        self.inner.discard_stage(name)
    }
}

#[test]
fn a_document_changed_since_the_open_read_it_is_left_alone() {
    let (prior, _) = source();
    let model = holding(&[(OVERRIDES, &prior)]);
    let files = Newer {
        inner: model.clone(),
        reads: AtomicUsize::new(0),
    };
    assert!(Storage::open(Box::new(files), SID).is_err());
    assert_eq!(model.snapshot()[OVERRIDES], b"newer");
    assert_eq!(model.writes.load(Ordering::Acquire), 0);
}

/// `real` opens this pair on real files.
pub(super) fn real_pair() -> (Vec<u8>, Vec<u8>, String) {
    let (prior, intended) = source();
    let copy = backup(&prior);
    (prior, intended, copy)
}
