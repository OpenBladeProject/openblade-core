#![allow(dead_code)]
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::Arc,
};

pub(crate) mod sealed;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Reserved,
    Active,
    Retiring,
    Retired,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Record {
    pub(crate) phase: Phase,
    pub(crate) sequence: u64,
    pub(crate) predecessor: String,
    pub(crate) installation: String,
    pub(crate) epoch: String,
    pub(crate) artifact: String,
    pub(crate) process: String,
    pub(crate) nonce: String,
}
impl Record {
    pub(crate) fn bytes(&self) -> Vec<u8> {
        format!(
            "OpenBlade.NativeOwner.v1\n{:?}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n",
            self.phase,
            self.sequence,
            self.predecessor,
            self.installation,
            self.epoch,
            self.artifact,
            self.process,
            self.nonce
        )
        .into_bytes()
    }
    pub(crate) fn parse(bytes: &[u8]) -> io::Result<Self> {
        if bytes.is_empty()
            || bytes.len() > 4096
            || bytes.iter().any(|b| *b != 10 && !(0x20..=0x7e).contains(b))
        {
            return Err(deny());
        }
        let text = std::str::from_utf8(bytes).map_err(|_| deny())?;
        let f: Vec<_> = text.split('\n').collect();
        if f.len() != 10 || f[0] != "OpenBlade.NativeOwner.v1" || !f[9].is_empty() {
            return Err(deny());
        }
        let phase = match f[1] {
            "Reserved" => Phase::Reserved,
            "Active" => Phase::Active,
            "Retiring" => Phase::Retiring,
            "Retired" => Phase::Retired,
            _ => return Err(deny()),
        };
        let record = Self {
            phase,
            sequence: f[2].parse().map_err(|_| deny())?,
            predecessor: f[3].into(),
            installation: f[4].into(),
            epoch: f[5].into(),
            artifact: f[6].into(),
            process: f[7].into(),
            nonce: f[8].into(),
        };
        if record.sequence == 0
            || record.bytes() != bytes
            || !hex(&record.predecessor, 64)
            || !hex(&record.installation, 32)
            || !hex(&record.epoch, 32)
            || !hex(&record.nonce, 64)
            || !artifact(&record.artifact)
            || process(&record.process).is_none()
        {
            return Err(deny());
        }
        Ok(record)
    }
}
/// Whether `value` names a Service artifact.
fn artifact(value: &str) -> bool {
    value
        .strip_suffix("-service")
        .is_some_and(|digest| hex(digest, 64))
}
/// The process a record names, `pid:created`. A process id is 32 bits, as
/// NativeOwnerCustody.cs reads it.
fn process(value: &str) -> Option<(u32, u64)> {
    let (pid, created) = value.split_once(':')?;
    let (pid, created) = (pid.parse().ok()?, created.parse().ok()?);
    (pid != 0 && created != 0 && format!("{pid}:{created}") == value).then_some((pid, created))
}
/// The phases of an owner run that ended, in order: one record each.
pub(crate) const RUN: [Phase; 4] = [
    Phase::Reserved,
    Phase::Active,
    Phase::Retiring,
    Phase::Retired,
];
pub(crate) const RUN_RECORDS: u64 = RUN.len() as u64;
/// The most owner records a history may hold as files, beside its sealed
/// runs (`sealed`). Both readers refuse more (`Store::load_history`,
/// NativeOwnerCustody.cs), so a run is reserved only while all of its
/// records still fit (`Store::activate_bound`).
pub(crate) const MAXIMUM_RECORDS: u64 = 4096;
/// Whether `next` may follow `prior`: the next phase of the same run, or the
/// reservation of a new run after the previous one published Retired or was
/// only reserved. A reservation is published before anything can be written
/// and Active before the first write, so a run that stopped at its
/// reservation never started and leaves nothing to retire.
///
/// A new run belongs to the same installation. Another generation names
/// another epoch. A later process of the same generation, a restarted
/// Service, names the same epoch and artifact and is another process with
/// another nonce: identical identity never continues a history.
///
/// No run follows Active or Retiring. Admitting a proven crash would relax
/// exactly that phase check, here and in NativeOwnerCustody.cs, for a prior
/// run whose process has its exit record; the record format already names
/// each run's process and binds the exact record it follows.
pub(crate) fn require_transition(prior: &Record, next: &Record) -> io::Result<()> {
    follows(prior, &digest(&prior.bytes()), next)
}
/// `require_transition` for a prior record whose digest is already known.
fn follows(prior: &Record, head: &str, next: &Record) -> io::Result<()> {
    if Some(next.sequence) != prior.sequence.checked_add(1) || next.predecessor != head {
        return Err(deny());
    }
    let same = prior.installation == next.installation
        && prior.epoch == next.epoch
        && prior.artifact == next.artifact
        && prior.process == next.process
        && prior.nonce == next.nonce;
    if same
        && matches!(
            (&prior.phase, &next.phase),
            (Phase::Reserved, Phase::Active)
                | (Phase::Active, Phase::Retiring)
                | (Phase::Retiring, Phase::Retired)
        )
    {
        return Ok(());
    }
    let restarted = prior.epoch == next.epoch
        && prior.artifact == next.artifact
        && prior.process != next.process
        && prior.nonce != next.nonce;
    if !matches!(prior.phase, Phase::Reserved | Phase::Retired)
        || next.phase != Phase::Reserved
        || prior.installation != next.installation
        || prior.epoch == next.epoch && !restarted
    {
        return Err(deny());
    }
    Ok(())
}
/// The generation that opened a run.
#[derive(Debug, PartialEq, Eq)]
struct Generation {
    installation: String,
    epoch: String,
    artifact: String,
}
/// One authenticated Active owner of a history.
pub(crate) struct Owner<'a> {
    pub(crate) nonce: &'a str,
    pub(crate) installation: &'a str,
    pub(crate) epoch: &'a str,
    pub(crate) artifact: &'a str,
}
/// The runs of one history. A process owns at most one run of a generation,
/// so a reservation that names an earlier run's epoch and process is a
/// replayed or forged identity, wherever in the history that run lies, and
/// so is an Active record that names an earlier owner's nonce.
///
/// A history keeps every run for the life of the installation, so this holds
/// each identity in binary and each generation once.
#[derive(Default)]
pub(crate) struct Runs {
    epochs: BTreeMap<String, u32>,
    opened: BTreeSet<(u32, u32, u64)>,
    owners: BTreeMap<[u8; 32], Arc<Generation>>,
    latest: Option<Arc<Generation>>,
}
impl Runs {
    /// Whether an earlier reservation opened the run `record` names.
    pub(crate) fn opened(&self, record: &Record) -> bool {
        self.epochs
            .get(&record.epoch)
            .zip(process(&record.process))
            .is_some_and(|(&epoch, (pid, created))| self.opened.contains(&(epoch, pid, created)))
    }
    /// The Active owner that `nonce` names.
    pub(crate) fn owner<'a>(&'a self, nonce: &'a str) -> Option<Owner<'a>> {
        let generation = self.owners.get(&nonce_bytes(nonce)?)?;
        Some(Owner {
            nonce,
            installation: &generation.installation,
            epoch: &generation.epoch,
            artifact: &generation.artifact,
        })
    }
    /// The number of Active owners.
    pub(crate) fn owners(&self) -> usize {
        self.owners.len()
    }
    /// Admits `record` into the history: a reservation opens a run that no
    /// earlier reservation opened, and an Active record names a new owner.
    pub(crate) fn admit(&mut self, record: &Record) -> io::Result<()> {
        let admitted = match record.phase {
            Phase::Reserved => {
                let (pid, created) = process(&record.process).ok_or_else(deny)?;
                let next = u32::try_from(self.epochs.len()).map_err(|_| deny())?;
                let epoch = match self.epochs.get(&record.epoch) {
                    Some(&epoch) => epoch,
                    None => *self.epochs.entry(record.epoch.clone()).or_insert(next),
                };
                self.opened.insert((epoch, pid, created))
            }
            Phase::Active => {
                let generation = self.generation(record);
                self.owners
                    .insert(nonce_bytes(&record.nonce).ok_or_else(deny)?, generation)
                    .is_none()
            }
            Phase::Retiring | Phase::Retired => true,
        };
        if admitted { Ok(()) } else { Err(deny()) }
    }
    fn generation(&mut self, record: &Record) -> Arc<Generation> {
        if let Some(latest) = &self.latest
            && latest.installation == record.installation
            && latest.epoch == record.epoch
            && latest.artifact == record.artifact
        {
            return latest.clone();
        }
        let generation = Arc::new(Generation {
            installation: record.installation.clone(),
            epoch: record.epoch.clone(),
            artifact: record.artifact.clone(),
        });
        self.latest = Some(generation.clone());
        generation
    }
}
/// The bytes of a nonce in its one spelling, 64 lowercase hex digits.
fn nonce_bytes(nonce: &str) -> Option<[u8; 32]> {
    if !hex(nonce, 64) {
        return None;
    }
    let mut bytes = [0; 32];
    for (byte, digits) in bytes.iter_mut().zip(nonce.as_bytes().chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()?;
    }
    Some(bytes)
}
/// A history as its reader admits it, record by record from the first:
/// record files and the records sealed runs stand for alike.
#[derive(Default)]
pub(crate) struct Chain {
    pub(crate) last: Option<Record>,
    head: String,
    pub(crate) runs: Runs,
}
impl Chain {
    /// Admits the next record, whose bytes have `digest`.
    pub(crate) fn admit(&mut self, record: Record, digest: String) -> io::Result<()> {
        match &self.last {
            Some(prior) => follows(prior, &self.head, &record)?,
            None if record.sequence == 1
                && record.predecessor == "0".repeat(64)
                && record.phase == Phase::Reserved => {}
            None => return Err(deny()),
        }
        self.runs.admit(&record)?;
        self.last = Some(record);
        self.head = digest;
        Ok(())
    }
}
pub(crate) fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(crate) fn digest(b: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    Sha256::digest(b)
        .iter()
        .flat_map(|b| [b >> 4, b & 15])
        .map(|digit| char::from(DIGITS[usize::from(digit)]))
        .collect()
}
pub(crate) fn deny() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "native firmware ownership/admission remains unresolved",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn reserved() -> Record {
        Record {
            phase: Phase::Reserved,
            sequence: 1,
            predecessor: "0".repeat(64),
            installation: "1".repeat(32),
            epoch: "2".repeat(32),
            artifact: format!("{}-service", "3".repeat(64)),
            process: "17:1".into(),
            nonce: "4".repeat(64),
        }
    }
    fn next(prior: &Record, phase: Phase) -> Record {
        Record {
            phase,
            sequence: prior.sequence + 1,
            predecessor: digest(&prior.bytes()),
            ..prior.clone()
        }
    }
    #[test]
    fn durable_owner_requires_order_identity_and_exact_predecessor() {
        let reserved = reserved();
        assert_eq!(
            Record::parse(&reserved.bytes()).unwrap().bytes(),
            reserved.bytes()
        );
        let active = next(&reserved, Phase::Active);
        assert!(require_transition(&reserved, &active).is_ok());
        let retiring = next(&active, Phase::Retiring);
        let retired = next(&retiring, Phase::Retired);
        assert!(require_transition(&active, &retiring).is_ok());
        assert!(require_transition(&retiring, &retired).is_ok());
        for phase in [Phase::Reserved, Phase::Retiring, Phase::Retired] {
            assert!(require_transition(&reserved, &next(&reserved, phase)).is_err());
        }
        let mut replacement = next(&retired, Phase::Reserved);
        assert!(require_transition(&retired, &replacement).is_err());
        replacement.epoch = "5".repeat(32);
        assert!(require_transition(&retired, &replacement).is_ok());
        replacement.predecessor = "0".repeat(64);
        assert!(require_transition(&retired, &replacement).is_err());
        let mut changed = active.clone();
        changed.process = "17:2".into();
        assert!(require_transition(&reserved, &changed).is_err());
    }
    /// A restarted Service of the same generation reserves the next run only
    /// after Retired, as another process with another nonce and the same
    /// artifact and installation.
    #[test]
    fn a_later_process_of_the_generation_follows_only_an_ended_run() {
        let reserved = reserved();
        let active = next(&reserved, Phase::Active);
        let retiring = next(&active, Phase::Retiring);
        let retired = next(&retiring, Phase::Retired);
        let restarted = |prior: &Record| Record {
            process: "18:2".into(),
            nonce: "6".repeat(64),
            ..next(prior, Phase::Reserved)
        };
        // A reservation that never became Active opened nothing.
        for ended in [&retired, &reserved] {
            assert!(require_transition(ended, &restarted(ended)).is_ok());
        }
        for unretired in [&active, &retiring] {
            assert!(require_transition(unretired, &restarted(unretired)).is_err());
        }
        let change = |edit: fn(&mut Record)| {
            let mut record = restarted(&retired);
            edit(&mut record);
            require_transition(&retired, &record)
        };
        assert!(change(|r| r.process = "17:1".into()).is_err());
        assert!(change(|r| r.nonce = "4".repeat(64)).is_err());
        assert!(change(|r| r.artifact = format!("{}-service", "7".repeat(64))).is_err());
        assert!(change(|r| r.installation = "8".repeat(32)).is_err());
        assert!(change(|r| r.phase = Phase::Active).is_err());
        assert!(change(|r| r.sequence += 1).is_err());
        assert!(change(|r| r.predecessor = "0".repeat(64)).is_err());
        // Another generation still needs only its own epoch.
        assert!(change(|r| r.epoch = "5".repeat(32)).is_ok());
    }
    #[test]
    fn a_process_opens_one_run_of_a_generation() {
        let mut runs = Runs::default();
        let first = reserved();
        runs.admit(&first).unwrap();
        // Later phases of the run it opened.
        runs.admit(&next(&first, Phase::Active)).unwrap();
        let mut other = first.clone();
        other.process = "18:2".into();
        runs.admit(&other).unwrap();
        other.epoch = "5".repeat(32);
        other.process = "17:1".into();
        runs.admit(&other).unwrap();
        assert!(runs.admit(&first).is_err());
        // The owner that a nonce names, in its one spelling.
        assert_eq!(runs.owners(), 1);
        let owner = runs.owner(&first.nonce).unwrap();
        assert_eq!(
            (owner.epoch, owner.installation, owner.artifact),
            (
                first.epoch.as_str(),
                first.installation.as_str(),
                first.artifact.as_str()
            )
        );
        assert!(runs.owner(&"A".repeat(64)).is_none());
        assert!(runs.owner(&"5".repeat(64)).is_none());
        // Another process never names an earlier owner's nonce.
        assert!(runs.admit(&next(&other, Phase::Active)).is_err());
    }
    #[test]
    fn crashes_unknown_or_partial_records_never_certify_retirement() {
        let b = reserved().bytes();
        for n in 0..b.len() {
            assert!(Record::parse(&b[..n]).is_err());
        }
        let text = String::from_utf8(b).unwrap();
        assert!(Record::parse(text.replace("Reserved", "Exited").as_bytes()).is_err());
        assert!(Record::parse(text.replace("\n1\n", "\n01\n").as_bytes()).is_err());
    }
}
