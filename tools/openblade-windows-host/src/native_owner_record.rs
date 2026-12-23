#![allow(dead_code)]
use sha2::{Digest, Sha256};
use std::io;
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Reserved,
    Active,
    Retiring,
    Retired,
}
#[derive(Clone, Debug)]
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
            || record.artifact.len() != 72
            || !hex(&record.artifact[..64], 64)
            || !record.artifact.ends_with("-service")
            || record.process.split(':').count() != 2
            // A process id is 32 bits, as NativeOwnerCustody.cs reads it.
            || !record
                .process
                .split(':')
                .next()
                .is_some_and(|pid| pid.parse::<u32>().is_ok())
            || record.process.split(':').any(|v| {
                v.parse::<u64>().is_err()
                    || v.parse::<u64>().is_ok_and(|n| n == 0 || n.to_string() != v)
            })
        {
            return Err(deny());
        }
        Ok(record)
    }
}
/// The records of one owner run: Reserved, Active, Retiring, Retired.
pub(crate) const RUN_RECORDS: u64 = 4;
/// The most owner records a history may hold. Both readers refuse a longer
/// one (`Store::load_history`, NativeOwnerCustody.cs), so a run is reserved
/// only while all of its records still fit (`Store::activate_bound`).
pub(crate) const MAXIMUM_RECORDS: u64 = 4096;
/// Whether `next` may follow `prior`: the next phase of the same run, or the
/// reservation of a new run after the previous one published Retired.
///
/// A new run belongs to the same installation. Another generation names
/// another epoch. A later process of the same generation, a restarted
/// Service, names the same epoch and artifact and is another process with
/// another nonce: identical identity never continues a history.
///
/// Every new run follows Retired. Admitting a proven crash would relax
/// exactly that phase check, here and in NativeOwnerCustody.cs, for a prior
/// run whose process has its exit record; the record format already names
/// each run's process and binds the exact record it follows.
pub(crate) fn require_transition(prior: &Record, next: &Record) -> io::Result<()> {
    if Some(next.sequence) != prior.sequence.checked_add(1)
        || next.predecessor != digest(&prior.bytes())
    {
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
    if prior.phase != Phase::Retired
        || next.phase != Phase::Reserved
        || prior.installation != next.installation
        || prior.epoch == next.epoch && !restarted
    {
        return Err(deny());
    }
    Ok(())
}
/// The runs of one history. A process owns at most one run of a generation,
/// so a reservation that names an earlier run's epoch and process is a
/// replayed or forged identity, wherever in the history that run lies.
#[derive(Default)]
pub(crate) struct Runs(std::collections::BTreeSet<(String, String)>);
impl Runs {
    /// Whether an earlier reservation opened the run `record` names.
    pub(crate) fn opened(&self, record: &Record) -> bool {
        self.0
            .contains(&(record.epoch.clone(), record.process.clone()))
    }
    /// Admits `record` into the history: a reservation opens a run that no
    /// earlier reservation opened.
    pub(crate) fn admit(&mut self, record: &Record) -> io::Result<()> {
        if record.phase == Phase::Reserved
            && !self
                .0
                .insert((record.epoch.clone(), record.process.clone()))
        {
            return Err(deny());
        }
        Ok(())
    }
}
pub(crate) fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(crate) fn digest(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|b| format!("{b:02x}"))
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
    fn a_later_process_of_the_generation_follows_only_a_retired_run() {
        let reserved = reserved();
        let active = next(&reserved, Phase::Active);
        let retiring = next(&active, Phase::Retiring);
        let retired = next(&retiring, Phase::Retired);
        let restarted = |prior: &Record| Record {
            process: "18:2".into(),
            nonce: "6".repeat(64),
            ..next(prior, Phase::Reserved)
        };
        assert!(require_transition(&retired, &restarted(&retired)).is_ok());
        for unretired in [&reserved, &active, &retiring] {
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
