//! The one reader of the saved profile store (`profiles.json`, the battery
//! preferences and the marker that commits them). It admits exactly what
//! managed `BatteryConfigurationStore` admits: the envelope inspection, then
//! the domain's `read_aggregate`, both pinned by managed-recorded vectors.
//! Whatever managed quarantines is refused here with one typed error
//! ([`refused`]), and nothing in this file writes.
use super::Files;
use crate::configuration::{self, File, Inspection, RecoveryRecord, Snapshot};
pub(in super::super) use crate::service_status::CONFIGURATION_REFUSED as QUARANTINE_BLOCKED;
use openblade_domain::profile_set::{
    Capabilities, ProfileSet, ValidationPolicy, Validator,
    preferences::{Preferences, read_aggregate},
    text::same_ordinal_ignoring_case,
};
use std::io;

/// The three documents in managed's order.
pub(super) const NAMES: [&str; 3] = [
    configuration::PROFILE,
    configuration::PREFERENCES,
    configuration::COMMIT,
];

/// The saved configuration is one managed would quarantine. An unreadable
/// file is never this: that is the read's own error.
#[derive(Debug)]
struct Refused;
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(QUARANTINE_BLOCKED)
    }
}
impl std::error::Error for Refused {}

pub(in super::super) fn refused() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, Refused)
}

pub(in super::super) fn is_refused(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|cause| cause.is::<Refused>())
}

/// A committed aggregate as it is stored.
pub(super) struct Committed {
    // Only a store that saves profiles reads these.
    #[cfg_attr(not(feature = "service-profiles-v1"), allow(dead_code))]
    pub(super) documents: [Option<Vec<u8>>; 3],
    pub(super) profiles: ProfileSet,
    #[cfg_attr(not(feature = "service-profiles-v1"), allow(dead_code))]
    pub(super) preferences: Preferences,
    /// The stored documents are not what managed would write for them.
    #[cfg_attr(not(feature = "service-profiles-v1"), allow(dead_code))]
    pub(super) migrated: bool,
}

/// Exact RZ09-0581 only: this composition serves no other model. Duplicate
/// application paths are found as managed finds them.
pub(super) fn validator() -> (Capabilities, Validator) {
    let capabilities = Capabilities::rz09_0581();
    let policy = ValidationPolicy::for_capabilities(&capabilities, &capabilities);
    (
        capabilities,
        Validator::new(policy, same_ordinal_ignoring_case),
    )
}

/// The committed aggregate, or `None` where nothing is stored. A recorded
/// transaction refuses whatever the documents hold.
pub(super) fn read(files: &dyn Files) -> io::Result<Option<Committed>> {
    if files.read(configuration::RECOVERY_REQUIRED)?.is_some() {
        return Err(refused());
    }
    read_unrecorded(files)
}

/// [`read`] for a transaction that verifies its own documents while its
/// record still stands.
pub(super) fn read_unrecorded(files: &dyn Files) -> io::Result<Option<Committed>> {
    let documents = read_documents(files)?;
    match inspect(&documents) {
        Inspection::Empty => Ok(None),
        Inspection::CommittedEnvelope { schema } => {
            let (Some(profile), Some(preferences)) = (&documents[0], &documents[1]) else {
                return Err(refused());
            };
            let aggregate = read_aggregate(schema, profile, preferences, &validator().1)
                .map_err(|_| refused())?;
            Ok(Some(Committed {
                profiles: aggregate.profiles,
                preferences: aggregate.preferences,
                migrated: aggregate.migrated,
                documents,
            }))
        }
        // The schema-less legacy profile is read only by its migration, which
        // runs before this; every other state is one managed preserves.
        Inspection::LegacyCandidate | Inspection::Preserve(_) => Err(refused()),
    }
}

/// Whether the stored documents are whole: committed by their marker, with no
/// unfinished transaction. It does not ask whether their settings can be used.
pub(super) fn verify_committed(files: &dyn Files) -> io::Result<()> {
    if files.read(configuration::RECOVERY_REQUIRED)?.is_some() {
        return Err(refused());
    }
    match inspect(&read_documents(files)?) {
        Inspection::Empty | Inspection::CommittedEnvelope { .. } => Ok(()),
        Inspection::LegacyCandidate | Inspection::Preserve(_) => Err(refused()),
    }
}

/// The three documents as they are stored, in managed's order.
pub(super) fn read_documents(files: &dyn Files) -> io::Result<[Option<Vec<u8>>; 3]> {
    let mut documents: [Option<Vec<u8>>; 3] = Default::default();
    for (bytes, name) in documents.iter_mut().zip(NAMES) {
        *bytes = files.read(name)?;
    }
    Ok(documents)
}

/// The envelope inspection of `documents`, for a caller that found no record.
pub(super) fn inspect(documents: &[Option<Vec<u8>>; 3]) -> Inspection {
    let file = |index: usize| {
        documents[index]
            .as_deref()
            .map_or(File::Missing, File::Bytes)
    };
    configuration::inspect(Snapshot {
        profile: file(0),
        preferences: file(1),
        commit: file(2),
        recovery: RecoveryRecord::Missing,
    })
}
