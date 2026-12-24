//! Sealed owner runs: the closed prefix of an owner history in a form that
//! does not cost four files for every start.
//!
//! A closed run is always the same records, and each record follows from the
//! run's identity, its sequence and the record before it. A sealed
//! file keeps exactly that identity, so every record it stands for is
//! derived byte for byte (`Segment::derive`) and nothing is lost: who owned
//! the laptop, which process and nonce, and the digest chain are all still
//! there, and a reader admits derived records exactly as it admits files.
//!
//! The file is canonical ASCII lines, each ending in LF:
//!
//! ```text
//! OpenBlade.NativeOwnerRuns.v1
//! segment number, from 1
//! sequence of the first record
//! SHA-256 of the record before it (64 zeroes for sequence 1)
//! sequence of the last record
//! SHA-256 of the last record
//! installation
//! number of runs
//! Generation EPOCH ARTIFACT      whenever they differ from the run before
//! ENDING PROCESS NONCE           one line for each run
//! ```
//!
//! The ending is `Retired` for a run of all four phases, or `Reserved` for a
//! run that never became Active and is its reservation alone. A later stage
//! that admits a proven crash adds another word for a run that ended without
//! Retired, with its own records and evidence; this reader refuses it.
//! NativeSealedOwnerRuns.cs reads the same files.
use super::{Phase, RUN, Record, artifact, deny, digest, hex, process};
use std::io;

const HEADER: &str = "OpenBlade.NativeOwnerRuns.v1";
const PREFIX: &str = "owner-runs-";
/// Where a sealed file is written before it is renamed into place. It is
/// never evidence: the records it was built from are deleted only after the
/// rename.
pub(crate) const STAGE: &str = "owner-runs.pending";
/// The runs of one sealed file. The writer seals exactly this many; a reader
/// takes fewer.
pub(crate) const RUNS: usize = 64;
/// The most sealed files of a history: 131,072 runs, 35 starts every day for
/// ten years.
pub(crate) const MAXIMUM: u64 = 2048;
/// The largest sealed file, `RUNS` runs of `RUNS` generations.
pub(crate) const BYTES: usize = 16384;

/// The file name of sealed file `number`.
pub(crate) fn name(number: u64) -> String {
    format!("{PREFIX}{number:020}.bin")
}

/// The number a sealed file's name carries, `None` for any other name.
pub(crate) fn number(file: &str) -> Option<u64> {
    let number = file
        .strip_prefix(PREFIX)?
        .strip_suffix(".bin")?
        .parse()
        .ok()?;
    (number != 0 && name(number) == file).then_some(number)
}

/// How a closed run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ending {
    /// It retired.
    Retired,
    /// It never became Active.
    Reserved,
}

impl Ending {
    /// The word of its run line.
    fn word(self) -> &'static str {
        match self {
            Self::Retired => "Retired",
            Self::Reserved => "Reserved",
        }
    }

    /// The phases of its records, in order.
    fn phases(self) -> &'static [Phase] {
        match self {
            Self::Retired => &RUN,
            Self::Reserved => &RUN[..1],
        }
    }
}

/// A closed run.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Run {
    ending: Ending,
    epoch: String,
    artifact: String,
    process: String,
    nonce: String,
}

/// One sealed file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Segment {
    pub(crate) number: u64,
    first: u64,
    predecessor: String,
    last: u64,
    head: String,
    installation: String,
    runs: Vec<Run>,
}

/// A record derived from a sealed file.
pub(crate) struct Derived {
    pub(crate) record: Record,
    pub(crate) bytes: Vec<u8>,
    pub(crate) digest: String,
}

impl Segment {
    /// Seals `records`, whole closed runs in history order, as file `number`.
    /// It refuses anything the result would not derive again exactly.
    pub(crate) fn seal(number: u64, records: &[Record]) -> io::Result<Self> {
        let (Some(first), Some(last)) = (records.first(), records.last()) else {
            return Err(deny());
        };
        let segment = Self {
            number,
            first: first.sequence,
            predecessor: first.predecessor.clone(),
            last: last.sequence,
            head: digest(&last.bytes()),
            installation: first.installation.clone(),
            // Each run starts at its reservation. What it holds after that is
            // checked below, record by record.
            runs: records
                .chunk_by(|_, next| next.phase != Phase::Reserved)
                .map(|run| (&run[0], run.len()))
                .map(|(record, length)| Run {
                    ending: if length == 1 {
                        Ending::Reserved
                    } else {
                        Ending::Retired
                    },
                    epoch: record.epoch.clone(),
                    artifact: record.artifact.clone(),
                    process: record.process.clone(),
                    nonce: record.nonce.clone(),
                })
                .collect(),
        };
        let parsed = Self::parse(&segment.bytes())?;
        let derived = parsed.derive()?;
        if parsed != segment
            || derived.len() != records.len()
            || derived
                .iter()
                .zip(records)
                .any(|(derived, record)| derived.bytes != record.bytes())
        {
            return Err(deny());
        }
        Ok(segment)
    }

    pub(crate) fn bytes(&self) -> Vec<u8> {
        let mut text = format!(
            "{HEADER}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n",
            self.number,
            self.first,
            self.predecessor,
            self.last,
            self.head,
            self.installation,
            self.runs.len()
        );
        let mut generation = None;
        for run in &self.runs {
            if generation != Some((&run.epoch, &run.artifact)) {
                text += &format!("Generation {} {}\n", run.epoch, run.artifact);
                generation = Some((&run.epoch, &run.artifact));
            }
            text += &format!("{} {} {}\n", run.ending.word(), run.process, run.nonce);
        }
        text.into_bytes()
    }

    pub(crate) fn parse(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() > BYTES || bytes.iter().any(|b| *b != 10 && !(0x20..=0x7e).contains(b)) {
            return Err(deny());
        }
        let text = std::str::from_utf8(bytes).map_err(|_| deny())?;
        let mut lines = text.split('\n');
        let mut line = || lines.next().ok_or_else(deny);
        if line()? != HEADER {
            return Err(deny());
        }
        let number = line()?.parse().map_err(|_| deny())?;
        let first: u64 = line()?.parse().map_err(|_| deny())?;
        let predecessor = line()?.to_owned();
        let last: u64 = line()?.parse().map_err(|_| deny())?;
        let head = line()?.to_owned();
        let installation = line()?.to_owned();
        let count: usize = line()?.parse().map_err(|_| deny())?;
        let mut runs = Vec::new();
        let mut generation = None;
        for line in lines {
            let mut fields = line.split(' ');
            match (fields.next(), fields.next(), fields.next(), fields.next()) {
                (Some("Generation"), Some(epoch), Some(artifact), None) => {
                    generation = Some((epoch, artifact));
                }
                (Some(word), Some(process), Some(nonce), None) => {
                    let ending = [Ending::Retired, Ending::Reserved]
                        .into_iter()
                        .find(|ending| ending.word() == word)
                        .ok_or_else(deny)?;
                    let (epoch, artifact) = generation.ok_or_else(deny)?;
                    runs.push(Run {
                        ending,
                        epoch: epoch.into(),
                        artifact: artifact.into(),
                        process: process.into(),
                        nonce: nonce.into(),
                    });
                }
                // The empty line after the last LF; `bytes` below refuses it
                // anywhere else.
                (Some(""), None, None, None) => (),
                _ => return Err(deny()),
            }
        }
        let records: u64 = runs
            .iter()
            .map(|run: &Run| run.ending.phases().len() as u64)
            .sum();
        let segment = Self {
            number,
            first,
            predecessor,
            last,
            head,
            installation,
            runs,
        };
        if number == 0
            || number > MAXIMUM
            || first == 0
            || count == 0
            || count > RUNS
            || count != segment.runs.len()
            || first.checked_add(records - 1) != Some(last)
            || !hex(&segment.predecessor, 64)
            || !hex(&segment.head, 64)
            || !hex(&segment.installation, 32)
            || segment.runs.iter().any(|run| {
                !hex(&run.epoch, 32)
                    || !artifact(&run.artifact)
                    || process(&run.process).is_none()
                    || !hex(&run.nonce, 64)
            })
            // One spelling for each content: canonical numbers and one
            // Generation line exactly where the generation changes.
            || segment.bytes() != bytes
        {
            return Err(deny());
        }
        Ok(segment)
    }

    /// The records this file stands for, in order. They end in the head it
    /// names, so a changed line anywhere is refused here.
    pub(crate) fn derive(&self) -> io::Result<Vec<Derived>> {
        let mut derived = Vec::with_capacity(self.runs.len() * RUN.len());
        let mut predecessor = self.predecessor.clone();
        let mut sequence = self.first;
        for run in &self.runs {
            for phase in run.ending.phases() {
                let record = Record {
                    phase: phase.clone(),
                    sequence,
                    predecessor,
                    installation: self.installation.clone(),
                    epoch: run.epoch.clone(),
                    artifact: run.artifact.clone(),
                    process: run.process.clone(),
                    nonce: run.nonce.clone(),
                };
                let bytes = record.bytes();
                let digest = digest(&bytes);
                predecessor = digest.clone();
                sequence = sequence.checked_add(1).ok_or_else(deny)?;
                derived.push(Derived {
                    record,
                    bytes,
                    digest,
                });
            }
        }
        if predecessor != self.head {
            return Err(deny());
        }
        Ok(derived)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `count` closed runs after `prior`, two generations in turn when `mixed`.
    fn runs(count: u64, mixed: bool) -> Vec<Record> {
        let mut records: Vec<Record> = Vec::new();
        for run in 1..=count {
            let generation = if mixed && run % 2 == 0 { '5' } else { '2' };
            for phase in RUN {
                records.push(Record {
                    phase,
                    sequence: records.len() as u64 + 1,
                    predecessor: records
                        .last()
                        .map_or("0".repeat(64), |prior| digest(&prior.bytes())),
                    installation: "1".repeat(32),
                    epoch: generation.to_string().repeat(32),
                    artifact: format!("{}-service", "3".repeat(64)),
                    process: format!("4294967{run:03}:18446744073709551{run:03}"),
                    nonce: format!("{run:064x}"),
                });
            }
        }
        records
    }

    #[test]
    fn a_sealed_file_derives_the_records_it_replaced() {
        for (count, mixed) in [(1, false), (3, true), (RUNS as u64, true)] {
            let records = runs(count, mixed);
            let segment = Segment::seal(7, &records).unwrap();
            let bytes = segment.bytes();
            assert!(bytes.len() <= BYTES, "{}", bytes.len());
            let read = Segment::parse(&bytes).unwrap();
            assert_eq!(read, segment);
            let derived = read.derive().unwrap();
            assert_eq!(derived.len(), records.len());
            for (derived, record) in derived.iter().zip(&records) {
                assert_eq!(derived.bytes, record.bytes());
                assert_eq!(derived.digest, digest(&record.bytes()));
                assert_eq!(
                    Record::parse(&derived.bytes).unwrap().bytes(),
                    record.bytes()
                );
            }
        }
    }

    /// Only whole closed runs in history order are sealed.
    #[test]
    fn only_whole_closed_runs_are_sealed() {
        let whole = runs(3, false);
        assert!(Segment::seal(1, &whole).is_ok());
        assert!(Segment::seal(0, &whole).is_err());
        assert!(Segment::seal(MAXIMUM + 1, &whole).is_err());
        assert!(Segment::seal(1, &[]).is_err());
        assert!(Segment::seal(1, &runs(RUNS as u64 + 1, false)).is_err());
        // An open run at either end, and a run that is missing a record.
        for open in [&whole[..11], &whole[..10], &whole[1..], &whole[2..]] {
            assert!(Segment::seal(1, open).is_err());
        }
        // A run that never became Active is closed by its reservation alone.
        let reserved = Segment::seal(1, &whole[..9]).unwrap();
        assert!(
            String::from_utf8(reserved.bytes())
                .unwrap()
                .contains(&format!("\nReserved {} ", whole[8].process))
        );
        let derived = reserved.derive().unwrap();
        assert_eq!(derived.len(), 9);
        assert_eq!(derived[8].bytes, whole[8].bytes());
        let mut missing = whole.clone();
        missing.remove(5);
        assert!(Segment::seal(1, &missing).is_err());
        // Records that do not follow each other, and a foreign one.
        let mut swapped = whole.clone();
        swapped.swap(5, 6);
        assert!(Segment::seal(1, &swapped).is_err());
        let mut foreign = whole.clone();
        foreign[5].installation = "9".repeat(32);
        assert!(Segment::seal(1, &foreign).is_err());
        let mut forked = whole.clone();
        forked[4].predecessor = "0".repeat(64);
        assert!(Segment::seal(1, &forked).is_err());
        // Part of a later history is sealed with the record it follows.
        assert!(Segment::seal(2, &whole[4..]).is_ok());
    }

    #[test]
    fn a_torn_or_changed_sealed_file_is_refused() {
        let segment = Segment::seal(7, &runs(3, true)).unwrap();
        let bytes = segment.bytes();
        for n in 0..bytes.len() {
            assert!(Segment::parse(&bytes[..n]).is_err(), "{n}");
        }
        let reads = |text: &str| {
            Segment::parse(text.as_bytes())
                .and_then(|segment| segment.derive())
                .is_ok()
        };
        let text = String::from_utf8(bytes).unwrap();
        assert!(reads(&text));
        for (from, to) in [
            ("Runs.v1\n", "Runs.v2\n"),
            ("\n7\n", "\n07\n"),
            ("\n7\n", "\n+7\n"),
            ("\n7\n1\n", "\n7\n5\n"),
            ("\n12\n", "\n11\n"),
            ("\n3\n", "\n2\n"),
            // Another ending, a changed identity and a changed generation.
            ("Retired 4294967002", "Exited 4294967002"),
            ("Retired 4294967002", "Reserved 4294967002"),
            ("Retired 4294967002", "Active 4294967002"),
            ("Retired 4294967002", "Retired 4294967009"),
            ("Retired 4294967002", "Retired 04294967002"),
            ("Retired 4294967002", "Retired  4294967002"),
            ("0000002\n", "0000004\n"),
            ("Generation 5", "Generation 6"),
            (
                "Generation 2222",
                "Generation 5555555555555555555555555555555533",
            ),
            ("\nRetired", "\n\nRetired"),
        ] {
            let changed = text.replacen(from, to, 1);
            assert_ne!(changed, text, "{from:?}");
            assert!(!reads(&changed), "{from:?} -> {to:?}");
        }
        // A generation repeated where it did not change is another spelling.
        let same = Segment::seal(1, &runs(2, false)).unwrap().bytes();
        let same = String::from_utf8(same).unwrap();
        let line = same
            .split_inclusive('\n')
            .find(|line| line.starts_with("Generation"))
            .unwrap();
        let at = same.rfind("Retired").unwrap();
        assert!(reads(&same));
        assert!(!reads(&format!("{}{line}{}", &same[..at], &same[at..])));
    }

    #[test]
    fn names_are_canonical() {
        assert_eq!(name(12), "owner-runs-00000000000000000012.bin");
        assert_eq!(number(&name(12)), Some(12));
        for other in [
            STAGE,
            "owner-runs-00000000000000000000.bin",
            "owner-runs-12.bin",
            "owner-runs-+0000000000000000012.bin",
            "owner-runs-00000000000000000012.bin.tmp",
            "owner-00000000000000000012.bin",
        ] {
            assert_eq!(number(other), None, "{other}");
        }
    }
}
