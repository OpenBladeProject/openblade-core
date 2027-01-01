//! C# `CoolingPadStateStore` over one protected directory: each user's saved
//! settings and resume marker, the machine's ownership record and its settled
//! marker. An unreadable record never means that ownership is absent.
use super::{
    Cancel, Fault,
    documents::{self, Ownership},
};
use openblade_domain::cooling_pad::Settings;
use sha2::{Digest, Sha256};
use std::io;

/// The largest file managed reads.
pub(crate) const MAXIMUM_BYTES: usize = 64 * 1024;

/// The protected directory's files. Every call checks the directory and the
/// file it touches.
pub(crate) trait Files {
    /// The file's bytes, at most one more than `MAXIMUM_BYTES`; None without
    /// the file or the directory.
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>>;
    /// Replaces the file in one step, creating the directory if needed.
    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()>;
    /// Succeeds without the file or the directory.
    fn delete(&self, name: &str) -> io::Result<()>;
}

const OWNERSHIP: &str = "ownership.json";
const SETTLED: &str = "settled.json";

pub(crate) struct Store {
    files: Box<dyn Files + Send>,
}

impl Store {
    pub(crate) fn new(files: Box<dyn Files + Send>) -> Self {
        Self { files }
    }

    pub(crate) fn load_settings(&self, owner: &str, cancel: &Cancel) -> Result<Settings, Fault> {
        match self.read(&user_file("settings", owner), cancel)? {
            Some(bytes) => documents::read_settings(&bytes),
            None => Ok(Settings::default()),
        }
    }

    pub(crate) fn save_settings(
        &self,
        owner: &str,
        settings: &Settings,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        if !settings.is_well_formed() {
            return Err(Fault::Other("Cooling pad settings are invalid.".to_owned()));
        }
        let bytes = documents::write_settings(settings);
        self.write(&user_file("settings", owner), &bytes, cancel)
    }

    /// Whether the owner's last Apply managed the pad and the user has not
    /// released control since.
    pub(crate) fn load_resume_intent(&self, owner: &str, cancel: &Cancel) -> Result<bool, Fault> {
        self.marker(&user_file("resume", owner), cancel)
    }

    pub(crate) fn save_resume_intent(
        &self,
        owner: &str,
        resume: bool,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        self.set_marker(&user_file("resume", owner), resume, cancel)
    }

    /// Whether the retained ownership record has no unconfirmed submission. A
    /// damaged marker proves nothing, so it reads as "read first".
    pub(crate) fn load_settled(&self, cancel: &Cancel) -> Result<bool, Fault> {
        match self.marker(SETTLED, cancel) {
            Err(Fault::Other(_)) => Ok(false),
            loaded => loaded,
        }
    }

    pub(crate) fn save_settled(&self, settled: bool, cancel: &Cancel) -> Result<(), Fault> {
        self.set_marker(SETTLED, settled, cancel)
    }

    pub(crate) fn load_ownership(&self, cancel: &Cancel) -> Result<Option<Ownership>, Fault> {
        self.read(OWNERSHIP, cancel)?
            .map(|bytes| documents::read_ownership(&bytes))
            .transpose()
    }

    pub(crate) fn save_ownership(&self, record: &Ownership, cancel: &Cancel) -> Result<(), Fault> {
        documents::validate(record)?;
        self.write(OWNERSHIP, &documents::write_ownership(record), cancel)
    }

    pub(crate) fn clear_ownership(&self, cancel: &Cancel) -> Result<(), Fault> {
        cancel.check()?;
        Ok(self.files.delete(OWNERSHIP)?)
    }

    fn marker(&self, name: &str, cancel: &Cancel) -> Result<bool, Fault> {
        match self.read(name, cancel)? {
            Some(bytes) => documents::read_marker(&bytes).map(|()| true),
            None => Ok(false),
        }
    }

    fn set_marker(&self, name: &str, present: bool, cancel: &Cancel) -> Result<(), Fault> {
        if present {
            return self.write(name, &documents::write_marker(), cancel);
        }
        cancel.check()?;
        Ok(self.files.delete(name)?)
    }

    fn read(&self, name: &str, cancel: &Cancel) -> Result<Option<Vec<u8>>, Fault> {
        cancel.check()?;
        let bytes = self.files.read(name)?;
        if bytes
            .as_ref()
            .is_some_and(|bytes| !(1..=MAXIMUM_BYTES).contains(&bytes.len()))
        {
            return Err(Fault::Other(
                "Cooling pad state has an invalid size.".to_owned(),
            ));
        }
        Ok(bytes)
    }

    fn write(&self, name: &str, bytes: &[u8], cancel: &Cancel) -> Result<(), Fault> {
        cancel.check()?;
        Ok(self.files.write(name, bytes)?)
    }
}

/// `PathForOwner` and `ResumePathForOwner`: the user's SID hashed, in upper
/// case.
fn user_file(kind: &str, owner: &str) -> String {
    let hash: String = Sha256::digest(owner.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect();
    format!("{kind}-{hash}.json")
}

#[cfg(test)]
mod tests;
