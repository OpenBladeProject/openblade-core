//! The proof that this process still holds the owner history it read: the
//! directory, the writer lock and the record that the history ends in.
//!
//! Every admission takes it, and a proof that fails denies the process for as
//! long as it lives. So that record stays open from the moment its bytes were
//! read. Nobody can then refuse this process its own evidence, neither with a
//! handle nor with a byte-range lock (`paths::Unlocked`), and Windows refuses
//! everybody else a handle that could write, rename or delete it.
//!
//! A record that this process publishes is open without sharing until it is
//! in place, and its handle here can only follow. Another program can take
//! the file in between. That says nothing about the record, whose bytes were
//! read back before it got its name, so the custody stands and the next proof
//! looks again. No write depends on it: an activation ends with the record in
//! hand (`Store::hold_last`).
use super::*;
use std::cell::{Cell, RefCell};

/// The record that ends the history.
#[derive(Default)]
pub(super) struct LastRecord {
    file: RefCell<Option<File>>,
    /// Whether this process published it after it read the history.
    published: Cell<bool>,
}

impl LastRecord {
    /// The history was read and ends in `file`, or in nothing.
    pub(super) fn read(&self, file: Option<File>) {
        self.file.replace(file);
        self.published.set(false);
    }

    /// This process published the record that now ends the history.
    pub(super) fn published(&self) {
        self.file.take();
        self.published.set(true);
    }

    /// Closes the file for an operation of this process that opens it. The
    /// history is read again after it.
    pub(super) fn release(&self) {
        self.file.take();
    }
}

#[cfg(feature = "service-thermal-mutation-v1")]
impl Store {
    pub(super) fn owner_custody(&self) -> io::Result<()> {
        self.check(&self.root, Policy::ROOT)?;
        paths::check_regular_file(&self.lock)?;
        self.check(&self.lock, Policy::Record)?;
        match self.hold_last() {
            Err(error) if self.last_file.published.get() && crate::held_file::is_held(&error) => {
                Ok(())
            }
            proved => proved,
        }
    }

    /// Proves the record that ends the history through the handle this
    /// process keeps, and opens it where it has none.
    pub(super) fn hold_last(&self) -> io::Result<()> {
        let Some(last) = &self.last else {
            return Ok(());
        };
        let name = history::record_name(last.sequence);
        let mut held = self.last_file.file.borrow_mut();
        let file = match &mut *held {
            Some(file) => {
                self.check_record(file)?;
                file
            }
            none => none.insert(self.open_record(&name)?),
        };
        if paths::final_path(file)? != paths::final_path_in(&self.root, &name)?
            || bounded(file)? != last.bytes()
        {
            return Err(deny());
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "service-thermal-mutation-v1"))]
#[path = "owner_custody_tests.rs"]
mod tests;
