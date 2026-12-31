//! The launch and drain records of one generation, and the sealed files that
//! replace old pairs of them
//! (docs/windows-native-package-epochs.md, "Sealed runs").
//!
//! Both records of a drained launch follow from the generation's own
//! identity and the process, so a sealed file keeps only the processes. A
//! sealed file is canonical ASCII lines:
//!
//! ```text
//! OpenBlade.NativeDrainedLaunches.v1
//! epoch
//! file number, from 1
//! number of launches
//! SHA-256 over the launch and drain records (`Generation::set`)
//! Drained PROCESS      one line for each launch, by record name
//! ```
//!
//! `Drained` is the only ending a line can name today. A later stage that
//! seals exited launches adds another word, which this reader refuses.
//! NativeSealedLaunches.cs reads the same files.
use super::{Epoch, deny, digest, encode, encode64};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
};

const HEADER: &str = "OpenBlade.NativeDrainedLaunches.v1";
const PREFIX: &str = "launches-";
/// Where a sealed file is written before it is renamed. Never evidence.
pub(super) const STAGE: &str = "launches.pending";
/// The launches of one sealed file. The writer seals exactly this many; a
/// reader takes fewer.
pub(super) const LAUNCHES: usize = 64;
/// The most sealed files of a generation: 131,072 launches.
pub(super) const MAXIMUM: usize = 2048;
/// The most files one start seals, as `owner_seal` bounds it.
#[cfg(feature = "service-thermal-mutation-v1")]
const PER_START: usize = 4;

/// The process of a launch: its id and creation time.
pub(super) type Process = (u32, u64);

/// The end of a launch's record names, `pid-created.bin`.
fn key((pid, created): Process) -> String {
    format!("{pid}-{created}.bin")
}
pub(super) fn launch_name(process: Process) -> String {
    format!("launch-{}", key(process))
}
fn drain_name(process: Process) -> String {
    format!("drain-{}", key(process))
}
/// The process `value` names as `pid SEPARATOR created`, in its one spelling.
fn process(value: &str, separator: char) -> Option<Process> {
    let (pid, created) = value.split_once(separator)?;
    let process: Process = (pid.parse().ok()?, created.parse().ok()?);
    (process.0 != 0
        && process.1 != 0
        && i64::try_from(process.1).is_ok()
        && format!("{}{separator}{}", process.0, process.1) == value)
        .then_some(process)
}
pub(super) fn key_process(key: &str) -> Option<Process> {
    process(key.strip_suffix(".bin")?, '-')
}

fn name(number: u64) -> String {
    format!("{PREFIX}{number:020}.bin")
}
/// The number a sealed file's name carries, `None` for any other name.
pub(super) fn number(file: &str) -> Option<u64> {
    let number = file
        .strip_prefix(PREFIX)?
        .strip_suffix(".bin")?
        .parse()
        .ok()?;
    (number != 0 && name(number) == file).then_some(number)
}

/// The identity every launch and drain record of a generation states.
pub(super) struct Generation {
    epoch: String,
    origin: String,
    request: String,
    package: String,
    service: String,
    image: String,
    drain: &'static str,
}
impl Generation {
    pub(super) fn new(
        epoch: &Epoch,
        origin: &[u8],
        image: &Path,
        read_only_mailbox: bool,
    ) -> io::Result<Self> {
        use std::os::windows::ffi::OsStrExt;
        let path: Vec<u8> = image
            .as_os_str()
            .encode_wide()
            .flat_map(u16::to_le_bytes)
            .collect();
        if path.is_empty() || path.len() > 8192 {
            return Err(deny());
        }
        Ok(Self {
            epoch: epoch.id.clone(),
            origin: digest(origin),
            request: epoch.request.clone(),
            package: epoch.package.clone(),
            service: epoch.service.clone(),
            image: encode64(&path),
            drain: if read_only_mailbox {
                "OpenBlade.NativeTransportDrain.v1"
            } else {
                "OpenBlade.NativeStatusDrain.v2"
            },
        })
    }
    pub(super) fn launch(&self, (pid, created): Process) -> Vec<u8> {
        encode(
            "OpenBlade.NativeServiceLaunch.v1",
            &[
                &self.epoch,
                &self.origin,
                &self.request,
                &self.package,
                &self.service,
                &pid.to_string(),
                &created.to_string(),
                "0",
                "LocalSystem-primary-session0",
                &self.image,
            ],
        )
    }
    pub(super) fn drain(&self, launch: &[u8], (pid, created): Process) -> Vec<u8> {
        encode(
            self.drain,
            &[
                &self.epoch,
                &digest(launch),
                &pid.to_string(),
                &created.to_string(),
            ],
        )
    }
    /// The digest over the records of `processes`.
    fn set(&self, processes: &[Process]) -> String {
        let digests: Vec<_> = processes
            .iter()
            .flat_map(|&process| {
                let launch = self.launch(process);
                [digest(&launch), digest(&self.drain(&launch, process))]
            })
            .collect();
        digest(&encode(
            "OpenBlade.NativeDrainedLaunchSet.v1",
            &digests.iter().map(String::as_str).collect::<Vec<_>>(),
        ))
    }
    fn encode(&self, number: u64, processes: &[Process]) -> Vec<u8> {
        let mut fields = vec![
            self.epoch.clone(),
            number.to_string(),
            processes.len().to_string(),
            self.set(processes),
        ];
        fields.extend(
            processes
                .iter()
                .map(|(pid, created)| format!("Drained {pid}:{created}")),
        );
        encode(
            HEADER,
            &fields.iter().map(String::as_str).collect::<Vec<_>>(),
        )
    }
    /// The processes of sealed file `number`, which must be the one spelling
    /// of launches this generation drained.
    pub(super) fn parse(&self, number: u64, bytes: &[u8]) -> io::Result<Vec<Process>> {
        let count = bytes.iter().filter(|b| **b == b'\n').count();
        let lines = super::lines(bytes, HEADER, count.checked_sub(1).ok_or_else(deny)?)?;
        let processes = lines
            .get(4..)
            .ok_or_else(deny)?
            .iter()
            .map(|line| process(line.strip_prefix("Drained ")?, ':'))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(deny)?;
        if processes.is_empty()
            || processes.len() > LAUNCHES
            || !processes.is_sorted_by(|a, b| key(*a) < key(*b))
            || self.encode(number, &processes) != bytes
        {
            return Err(deny());
        }
        Ok(processes)
    }
}

/// The attempt history of a generation before this process.
#[derive(Debug)]
pub(super) struct History {
    /// The launches without a drain record. None of them is ever sealed.
    pub(super) undrained: super::Undrained,
    /// The launch created last, drained or not.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(super) latest: Option<Process>,
    /// The processes of the sealed launches.
    pub(super) sealed: BTreeSet<Process>,
    pub(super) foldable: Foldable,
}
/// What a later fold needs of a `History`.
#[derive(Debug, Default)]
pub(super) struct Foldable {
    /// The number of sealed files.
    files: u64,
    /// The drained launches in record files, by record name.
    drained: Vec<Process>,
    /// The launches a sealed file covers whose records are still there.
    covered: BTreeSet<Process>,
}

impl History {
    /// Reads the sealed files `numbers`, then judges the launches and drains
    /// in record files, by the end of their names. A record that a sealed
    /// file covers is what an interrupted deletion left: it must equal the
    /// record the sealed file stands for.
    pub(super) fn read(
        generation: &Generation,
        mut numbers: Vec<u64>,
        launches: &BTreeMap<String, Vec<u8>>,
        drains: &BTreeMap<String, Vec<u8>>,
        mut read: impl FnMut(&str) -> io::Result<Vec<u8>>,
    ) -> io::Result<Self> {
        let mut history = Self {
            undrained: super::Undrained(Vec::new()),
            #[cfg(all(
                feature = "service-hyperboost-v1",
                feature = "service-profile-triggers-v1"
            ))]
            latest: None,
            sealed: BTreeSet::new(),
            foldable: Foldable::default(),
        };
        numbers.sort_unstable();
        for number in numbers {
            history.foldable.files += 1;
            if number != history.foldable.files {
                return Err(deny());
            }
            for process in generation.parse(number, &read(&name(number))?)? {
                if !history.sealed.insert(process) {
                    return Err(deny());
                }
            }
        }
        for name in launches.keys().chain(drains.keys()) {
            let process = key_process(name).ok_or_else(deny)?;
            let launch = generation.launch(process);
            let covered = history.sealed.contains(&process);
            if launches
                .get(name)
                .map_or(!covered, |bytes| *bytes != launch)
                || drains
                    .get(name)
                    .is_some_and(|bytes| *bytes != generation.drain(&launch, process))
            {
                return Err(deny());
            }
            if covered {
                history.foldable.covered.insert(process);
            }
        }
        for name in launches.keys() {
            let process = key_process(name).ok_or_else(deny)?;
            if history.sealed.contains(&process) {
                continue;
            }
            if drains.contains_key(name) {
                history.foldable.drained.push(process);
            } else {
                history.undrained.add(process);
            }
        }
        #[cfg(all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        ))]
        {
            let launched = launches.keys().filter_map(|name| key_process(name));
            let all = history.sealed.iter().copied().chain(launched);
            history.latest = all.max_by_key(|(_, created)| *created);
        }
        Ok(history)
    }
}

#[cfg(feature = "service-thermal-mutation-v1")]
impl Foldable {
    /// Seals drained launches, `LAUNCHES` at a time, and deletes what an
    /// earlier seal left. The caller holds the attempt custody and found a
    /// clean end. A failure leaves records or a stage, both of which the
    /// next start reads and folds.
    pub(super) fn seal(
        &mut self,
        generation: &Generation,
        folder: &crate::sealed_files::Folder<'_>,
    ) -> io::Result<()> {
        let delete = |process: Process| {
            let launch = generation.launch(process);
            folder.delete(&launch_name(process), |bytes| bytes == launch)?;
            let drain = generation.drain(&launch, process);
            folder.delete(&drain_name(process), |bytes| bytes == drain)
        };
        while let Some(process) = self.covered.first().copied() {
            delete(process)?;
            self.covered.remove(&process);
        }
        for _ in 0..PER_START {
            if self.drained.len() < LAUNCHES || self.files as usize == MAXIMUM {
                return Ok(());
            }
            let sealed: Vec<_> = self.drained.drain(..LAUNCHES).collect();
            self.files += 1;
            let bytes = generation.encode(self.files, &sealed);
            generation.parse(self.files, &bytes)?;
            folder.publish(STAGE, &name(self.files), &bytes)?;
            sealed.into_iter().try_for_each(delete)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "sealed_launches_tests.rs"]
mod tests;
