//! Managed `PersistentOverrideStore.LoadCoreAsync` where loading rewrites
//! `manual-overrides.json` (`PersistentOverrideStore.cs:235-280`): the open
//! replaces an override document this store does not read as it is with the
//! one managed writes for it (`profile_set::migrate_overrides`). Schemas 8 to
//! 10 it does read are left to the next save, as before.
//!
//! Managed keeps no copy of the original. This one does until the replacement
//! is read back, under a name that is the digest of its bytes, as the profile
//! migration keeps its backups.
use super::{Files, OVERRIDES, denied};
use openblade_domain::profile_set::migrate_overrides;
use sha2::{Digest, Sha256};
use std::io;

const UNCHANGED: &str =
    "Saved overrides could not be migrated; the original document is unchanged.";
const PRESERVED: &str = "Saved overrides could not be migrated or restored; the original document is preserved beside them.";

/// A migration the open writes once it has admitted everything else.
pub(super) struct Planned {
    prior: Vec<u8>,
    intended: Vec<u8>,
}

/// The replacement of a stored document this store refused with `refused`,
/// as one only a migration can read. A document managed would quarantine is
/// invalid here too, and one it would keep stays refused.
pub(super) fn plan(bytes: Option<&[u8]>, refused: io::Error) -> io::Result<Planned> {
    match (bytes, refused.kind()) {
        (Some(prior), io::ErrorKind::Unsupported) => match migrate_overrides(prior) {
            Ok(Some(intended)) => Ok(Planned {
                prior: prior.to_vec(),
                intended,
            }),
            Ok(None) => Err(refused),
            Err(_) => Err(denied()),
        },
        _ => Err(refused),
    }
}

fn backup(prior: &[u8]) -> String {
    let digest = format!("{:x}", Sha256::digest(prior));
    format!("{OVERRIDES}.migration-{}.backup", &digest[..32])
}

/// Removes the staging file a crash left while a migration replaced the
/// document. Only the stage of a migration has a backup of exactly the
/// document that still stands; any other stage stays evidence and refuses
/// the open.
pub(super) fn settle_stage(files: &dyn Files) -> io::Result<()> {
    if files.read(&format!("{OVERRIDES}.pending"))?.is_none() {
        return Ok(());
    }
    match files.read(OVERRIDES)? {
        Some(prior) if files.read(&backup(&prior))?.as_ref() == Some(&prior) => {
            files.discard_migration_stage(OVERRIDES, &backup(&prior), &prior)
        }
        _ => Ok(()),
    }
}

impl Planned {
    pub(super) fn intended(&self) -> &[u8] {
        &self.intended
    }

    /// Writes the backup, replaces the document and reads it back; returns
    /// the document that is stored now. A failure restores the original, or
    /// keeps its backup where that cannot be shown.
    pub(super) fn write(self, files: &dyn Files) -> io::Result<Vec<u8>> {
        let unchanged = || io::Error::other(UNCHANGED);
        let Self { prior, intended } = self;
        let holds =
            |bytes: &[u8]| matches!(files.read(OVERRIDES), Ok(Some(stored)) if stored == bytes);
        // The open admitted the journal and may have migrated the profiles
        // since it planned this.
        if !holds(&prior) {
            return Err(unchanged());
        }
        let backup = backup(&prior);
        files.discard_stage(&backup).map_err(|_| unchanged())?;
        // An interrupted migration of the same document left the same backup.
        let copied = || matches!(files.read(&backup), Ok(Some(stored)) if stored == prior);
        if !copied() && (files.replace(&backup, None, &prior).is_err() || !copied()) {
            let _ = files.discard_stage(&backup);
            if let Ok(Some(partial)) = files.read(&backup) {
                let _ = files.remove(&backup, &partial);
            }
            return Err(unchanged());
        }
        let replaced = files.replace(OVERRIDES, Some(&prior), &intended);
        if replaced.is_ok() && holds(&intended) {
            // Best effort: a leftover backup changes nothing the store means.
            let _ = files.remove(&backup, &prior);
            return Ok(intended);
        }
        // A replace that changed nothing leaves its stage; one that changed
        // the document has none.
        let restored = files.read(OVERRIDES).and_then(|current| {
            if current.as_ref() == Some(&prior) {
                files.discard_migration_stage(OVERRIDES, &backup, &prior)
            } else {
                files.replace(OVERRIDES, current.as_deref(), &prior)
            }
        });
        if restored.is_err() || !holds(&prior) {
            return Err(io::Error::other(PRESERVED));
        }
        let _ = files.remove(&backup, &prior);
        Err(unchanged())
    }
}
