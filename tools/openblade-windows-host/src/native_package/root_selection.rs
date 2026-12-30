//! The selection a loaded package was admitted with, read again at every
//! verification: `current.bin` and the newest selection record of the store's
//! root (docs/windows-native-origin-status.md, "What a user's hold on a record
//! does to a running process").
//!
//! Every user may read both files, and a verification that fails denies the
//! process for good. So neither is opened again while its name still leads to
//! the file held here: nobody can refuse a handle that is held, and
//! [`paths::Unlocked`] reads past a lock. Only a record that Setup publishes
//! while the epoch is provisional is opened later, and somebody may hold that
//! one ([`Promotion::held`]).
use super::{Epoch, KeptRecord, Promotion, deny, open_record, read_bytes};
use crate::{
    held_file,
    windows_protected_path::{self as paths, FileIdentity},
};
use std::{ffi::OsStr, fs::File, io, path::Path, time::Instant};

const CURRENT: &str = "current.bin";

/// The store's root, which the caller holds, and the protection its records
/// need.
pub(super) struct Store<'a> {
    pub(super) root: &'a File,
    pub(super) path: &'a Path,
    pub(super) check: fn(&File) -> io::Result<()>,
}

/// A record of the root, held open.
struct RootRecord {
    name: String,
    file: File,
    identity: FileIdentity,
}

impl RootRecord {
    fn open(store: &Store, name: &str) -> io::Result<Self> {
        // Setup replaces `current.bin` and no other record.
        let file = open_record(store.root, name, name == CURRENT, store.check)?;
        Ok(Self {
            identity: paths::check_regular_file(&file)?,
            name: name.to_owned(),
            file,
        })
    }

    /// Holds the record that is called `name` now, which is another file once
    /// Setup has published it. A `fixed` selection has no next record, so
    /// another file is refused, and is not even opened.
    fn renew(&mut self, store: &Store, name: &str, fixed: bool) -> io::Result<()> {
        if self.name == name && paths::identify(store.root, OsStr::new(name))? == self.identity {
            return (store.check)(&self.file);
        }
        if fixed {
            return Err(deny());
        }
        *self = Self::open(store, name)?;
        Ok(())
    }

    fn read(&self) -> io::Result<Vec<u8>> {
        read_bytes(&self.file, 16384)
    }
}

/// What a verification found, when it refused nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verified {
    /// The selection is the one it was.
    Unchanged,
    /// Setup has committed the provisional epoch.
    Committed,
    /// Somebody holds a record that Setup has published, so whether it has
    /// committed is not known yet.
    Held,
}

/// The files that say which epoch is selected.
pub(super) struct Selection {
    current: RootRecord,
    frontier: RootRecord,
    /// The phase record of a commit that this process has seen.
    committed: KeptRecord,
    promotion: Promotion,
}

impl Selection {
    /// Holds the current selection and returns its bytes, which the newest
    /// selection record must have too.
    pub(super) fn open(store: &Store) -> io::Result<(Self, Vec<u8>)> {
        let current = RootRecord::open(store, CURRENT)?;
        let selected = current.read()?;
        let frontier = RootRecord::open(store, &newest(store.path)?)?;
        if read_frontier(&frontier)? != selected {
            return Err(deny());
        }
        let selection = Self {
            current,
            frontier,
            committed: KeptRecord::new("Committed.bin"),
            promotion: Promotion::default(),
        };
        Ok((selection, selected))
    }

    /// Requires that the root still selects `epoch`, whose record is
    /// `selected`. Only Setup's commit of a provisional epoch is followed:
    /// both then become the committed one's. A replaced, changed or missing
    /// record is an error.
    pub(super) fn verify(
        &mut self,
        store: &Store,
        generation: &File,
        epoch: &mut Epoch,
        selected: &mut Vec<u8>,
        now: Instant,
    ) -> io::Result<Verified> {
        match self.advance(store, generation, epoch, selected, now) {
            Ok(Some((next, bytes))) => {
                *epoch = next;
                *selected = bytes;
                Ok(Verified::Committed)
            }
            Ok(None) => Ok(Verified::Unchanged),
            // Only a file that is not held here yet can be refused.
            Err(error) if held_file::is_held(&error) => {
                self.promotion.held(epoch, now)?;
                Ok(Verified::Held)
            }
            Err(error) => Err(error),
        }
    }

    /// The epoch that Setup has committed, with its record, once both files
    /// of the root have it.
    fn advance(
        &mut self,
        store: &Store,
        generation: &File,
        epoch: &Epoch,
        selected: &[u8],
        now: Instant,
    ) -> io::Result<Option<(Epoch, Vec<u8>)>> {
        let fixed = epoch.phase != "Provisional";
        self.committed.verify(store.check)?;
        self.current.renew(store, CURRENT, fixed)?;
        let current = self.current.read()?;
        self.frontier.renew(store, &newest(store.path)?, fixed)?;
        let frontier = read_frontier(&self.frontier)?;
        let phase = if current != selected || frontier != selected {
            Some(self.committed.read(generation, 16384, store.check)?)
        } else {
            None
        };
        let next =
            self.promotion
                .check(epoch, selected, &current, &frontier, phase.as_deref(), now)?;
        Ok(next.map(|next| (next, frontier)))
    }
}

/// The name of the newest selection record of the root at `path`.
fn newest(path: &Path) -> io::Result<String> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(path)? {
        let name = entry?.file_name();
        let name = name.to_str().ok_or_else(deny)?;
        if name.starts_with("selection-") {
            if names.len() >= 4096 {
                return Err(deny());
            }
            names.push(name.to_owned());
        }
    }
    names.into_iter().max().ok_or_else(deny)
}

/// The bytes of a selection record, whose name must be its own.
fn read_frontier(record: &RootRecord) -> io::Result<Vec<u8>> {
    let bytes = record.read()?;
    let epoch = Epoch::parse(&bytes)?;
    let rank = match epoch.phase.as_str() {
        "Provisional" => 0,
        "Committed" => 1,
        "Unresolved" => 2,
        "Retired" => 3,
        _ => return Err(deny()),
    };
    if record.name != format!("selection-{:020}-{rank}.bin", epoch.ordinal) {
        return Err(deny());
    }
    Ok(bytes)
}

#[cfg(all(test, feature = "service-thermal-mutation-v1"))]
impl Selection {
    /// The selection of `InstalledPackage::unproven`, which is never verified.
    pub(super) fn unproven(root: &File) -> Self {
        let record = || RootRecord {
            name: String::new(),
            file: root.try_clone().unwrap(),
            identity: FileIdentity {
                volume: 0,
                index: 0,
            },
        };
        Self {
            current: record(),
            frontier: record(),
            committed: KeptRecord::new("Committed.bin"),
            promotion: Promotion::default(),
        }
    }
}

#[cfg(test)]
#[path = "root_selection_tests.rs"]
mod tests;
