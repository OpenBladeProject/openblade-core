//! Independently reconstructible package/installation commitment. This module
//! grants no loaded-image, process, native-drain, or HID ownership authority.
#![allow(unsafe_code, dead_code)]

use crate::{
    sealed_files::record_end,
    windows_protected_path::{self as paths, Policy},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read},
    path::PathBuf,
    time::Instant,
};
use windows_sys::{
    Wdk::Storage::FileSystem::{FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT},
    Win32::{
        Security::Cryptography::*,
        Storage::FileSystem::{FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ},
        UI::Shell::FOLDERID_ProgramData,
    },
};

const ZERO: &str = "0000000000000000000000000000000000000000000000000000000000000000";
#[path = "native_package/identity_bound.rs"]
mod identity_bound;
use identity_bound::MAX_IDENTITY_BYTES;
#[path = "native_package/recipe.rs"]
mod recipe;
#[path = "native_package/sealed_launches.rs"]
mod sealed_launches;
use recipe::{GUARDIAN, GUARDIAN_ADMITTED, Recipe};
#[path = "native_package/root_selection.rs"]
mod root_selection;
use root_selection::{Selection, Store, Verified};
#[path = "native_package/trust_domain.rs"]
mod trust_domain;
use trust_domain::{
    RELEASE_INSTALLATION, RELEASE_KEYS, Refusal, TrustDomain, release_projection, trusted_keys,
};
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
#[path = "native_package/guardian_image.rs"]
mod guardian_image;
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
use openblade_windows_host::fan_stop_client::windows::GuardianImage;
/// Largest base64 artifact record a package carries: up to 8193 bytes of
/// record, which the managed encoder also refuses to exceed. An identity at
/// `MAX_IDENTITY_BYTES` plus its size, digest and imports fits. The package's
/// 16384-byte record bound limits all of them. The managed
/// `NativeArtifact.MaximumRecordBase64` states the same value.
const MAX_ARTIFACT_RECORD_BASE64: usize = 10924;

fn deny() -> io::Error {
    paths::denied("native package/epoch evidence is unavailable, changed, or unadmitted")
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
pub(crate) fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}
fn is_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(crate) fn lines<'a>(bytes: &'a [u8], header: &str, count: usize) -> io::Result<Vec<&'a str>> {
    if bytes.is_empty()
        || bytes.len() > 16384
        || bytes
            .iter()
            .any(|&b| b != 10 && !(0x20..=0x7e).contains(&b))
    {
        return Err(deny());
    }
    let value = std::str::from_utf8(bytes).map_err(|_| deny())?;
    let parts: Vec<_> = value.split('\n').collect();
    if parts.len() != count + 2 || parts[0] != header || parts.last() != Some(&"") {
        return Err(deny());
    }
    Ok(parts[1..parts.len() - 1].to_vec())
}
pub(crate) fn encode64(bytes: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for group in bytes.chunks(3) {
        let n = (group[0] as u32) << 16
            | (group.get(1).copied().unwrap_or(0) as u32) << 8
            | group.get(2).copied().unwrap_or(0) as u32;
        out.push(A[(n >> 18) as usize] as char);
        out.push(A[((n >> 12) & 63) as usize] as char);
        out.push(if group.len() > 1 {
            A[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if group.len() > 2 {
            A[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}
/// Where a launch, drain or read-run record is written before it is renamed
/// into place. It is never evidence: the record it would become does not
/// exist yet, and nothing that waits for that record has happened.
const ATTEMPT_STAGE: &str = "attempt.pending";
/// The stages of such a record. The second one, a sealed file's, is taken
/// while somebody holds the first; no process seals while it publishes.
const ATTEMPT_STAGES: [&str; 2] = [ATTEMPT_STAGE, sealed_launches::STAGE];
/// Publishes the new record `name` in `parent`, whose custody the caller
/// holds, by `until`. An existing record is never replaced.
pub(crate) fn create_attempt_record(
    parent: &File,
    name: &str,
    bytes: &[u8],
    until: Instant,
) -> io::Result<()> {
    publish_attempt_record(parent, name, bytes, until, &|file| {
        paths::verify_security(file, Policy::Record)
    })
}
/// `create_attempt_record` with the protection check given.
fn publish_attempt_record(
    parent: &File,
    name: &str,
    bytes: &[u8],
    until: Instant,
    check: &dyn Fn(&File) -> io::Result<()>,
) -> io::Result<()> {
    crate::sealed_files::Folder {
        directory: parent,
        check,
        until,
        boundary: &|_| Ok(()),
    }
    .publish_record(ATTEMPT_STAGES, name, bytes)
    .map_err(io::Error::from)
}

// One custody record plus 4096 launch/drain pairs, beside the sealed files and
// the two stages, is the shared C#/Rust limit. Admission reserves the final
// drain slot; drain publication never checks it.
const MAXIMUM_ATTEMPTS: usize = 4096;
const MAXIMUM_ATTEMPT_ENTRIES: usize = 1 + 2 * MAXIMUM_ATTEMPTS + sealed_launches::MAXIMUM + 2;
#[derive(Debug, PartialEq)]
enum AttemptRefusal {
    BudgetExhausted,
    HistoryOverLimit,
    MalformedHistory,
}
impl std::fmt::Display for AttemptRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "native attempt history: {self:?}")
    }
}
impl std::error::Error for AttemptRefusal {}
fn attempt_refusal(reason: AttemptRefusal) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}
/// The earlier launches of a generation that left no drain record, each as
/// an owner record names its process (`pid:created`). Only `History::read`
/// makes one, from the attempt history that
/// `require_launch_budget` reads under the attempt custody, so no holder can
/// claim that a launch drained.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Undrained(Vec<String>);
impl Undrained {
    /// Adds the launch of process `pid`, created at `created`.
    fn add(&mut self, (pid, created): sealed_launches::Process) {
        self.0.push(format!("{pid}:{created}"));
    }
    /// Whether `process`, as an owner record names it, is one of them.
    pub(crate) fn holds(&self, process: &str) -> bool {
        self.0.iter().any(|undrained| undrained == process)
    }
    #[cfg(test)]
    pub(crate) fn of(processes: &[&str]) -> Self {
        Self(
            processes
                .iter()
                .map(|&process| process.to_owned())
                .collect(),
        )
    }
}
/// Reads the generation's attempt history and admits the launch of `process`. An
/// undrained older launch is retained, and the result does not say how it
/// ended: only Setup can, once it holds this custody and finds no doubt a
/// process that had already ended would have to answer for
/// (WindowsNativeAttemptHistory.cs). The caller learns which are left
/// (`InstalledPackage::undrained_launches`): one whose owner run is still open
/// keeps every later process from writing.
fn require_launch_budget(
    names: Vec<String>,
    mut read: impl FnMut(&str) -> io::Result<Vec<u8>>,
    generation: &sealed_launches::Generation,
    process: sealed_launches::Process,
) -> io::Result<sealed_launches::History> {
    use std::collections::BTreeMap;
    if names.len() > MAXIMUM_ATTEMPT_ENTRIES {
        return Err(attempt_refusal(AttemptRefusal::HistoryOverLimit));
    }
    let mut launches = BTreeMap::new();
    let mut drains = BTreeMap::new();
    let mut sealed = Vec::new();
    let mut custody = false;
    let malformed = || attempt_refusal(AttemptRefusal::MalformedHistory);
    for name in names {
        if name == "custody.lock" {
            if custody {
                return Err(malformed());
            }
            custody = true;
            continue;
        }
        if name == sealed_launches::STAGE || name == ATTEMPT_STAGE {
            continue;
        }
        if let Some(number) = sealed_launches::number(&name) {
            sealed.push(number);
            continue;
        }
        let (target, key) = if let Some(key) = name.strip_prefix("launch-") {
            (&mut launches, key.to_owned())
        } else if let Some(key) = name.strip_prefix("drain-") {
            (&mut drains, key.to_owned())
        } else {
            return Err(malformed());
        };
        if !key.ends_with(".bin") || target.insert(key, read(&name)?).is_some() {
            return Err(malformed());
        }
    }
    if !custody {
        return Err(malformed());
    }
    if launches.len() > MAXIMUM_ATTEMPTS
        || drains.len() > MAXIMUM_ATTEMPTS
        || sealed.len() > sealed_launches::MAXIMUM
    {
        return Err(attempt_refusal(AttemptRefusal::HistoryOverLimit));
    }
    let history = sealed_launches::History::read(generation, sealed, &launches, &drains, read)
        .map_err(|_| malformed())?;
    if launches.len() == MAXIMUM_ATTEMPTS {
        return Err(attempt_refusal(AttemptRefusal::BudgetExhausted));
    }
    // A launch still in a record file is refused by its create-new. A sealed
    // one left no file to collide with.
    if history.sealed.contains(&process) {
        return Err(deny());
    }
    // An earlier process that started no earlier than this one means the
    // clock went back, so creation times name no last launch.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    let history = sealed_launches::History {
        latest: history.latest.filter(|latest| latest.1 < process.1),
        ..history
    };
    Ok(history)
}

fn publish_metadata_drain(
    epoch: &str,
    launch: &str,
    pid: u32,
    created: u64,
    publish: impl FnOnce(&str, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let bytes = encode(
        "OpenBlade.NativeStatusDrain.v2",
        &[epoch, launch, &pid.to_string(), &created.to_string()],
    );
    publish(&format!("drain-{pid}-{created}.bin"), &bytes)
}

pub(crate) fn encode(header: &str, fields: &[&str]) -> Vec<u8> {
    format!("{header}\n{}\n", fields.join("\n")).into_bytes()
}

struct StartupOwner {
    epoch: String,
    request: String,
    pid: u32,
    created: u64,
    session: u32,
    image: PathBuf,
}
impl StartupOwner {
    fn parse(bytes: &[u8]) -> io::Result<Self> {
        use std::os::windows::ffi::OsStringExt;
        // v1's final field remains literal ASCII; never reinterpret it as base64.
        let legacy = bytes.starts_with(b"OpenBlade.NativeStartupOwner.v1\n");
        let f = lines(
            bytes,
            if legacy {
                "OpenBlade.NativeStartupOwner.v1"
            } else {
                "OpenBlade.NativeStartupOwner.v2"
            },
            6,
        )?;
        let units: Vec<u16> = if legacy {
            f[5].encode_utf16().collect()
        } else {
            let raw = decode64_bounded(f[5], 10924)?;
            if !raw.len().is_multiple_of(2) {
                return Err(deny());
            }
            raw.as_chunks::<2>()
                .0
                .iter()
                .map(|v| u16::from_le_bytes(*v))
                .collect()
        };
        if units.is_empty() || units.len() > 4096 || units.contains(&0) {
            return Err(deny());
        }
        let pid: u32 = f[2].parse().map_err(|_| deny())?;
        let created: u64 = f[3].parse().map_err(|_| deny())?;
        let session: u32 = f[4].parse().map_err(|_| deny())?;
        if !is_hex(f[0], 32)
            || !is_hex(f[1], 32)
            || pid == 0
            || pid.to_string() != f[2]
            || created == 0
            || created > i64::MAX as u64
            || created.to_string() != f[3]
            || session.to_string() != f[4]
        {
            return Err(deny());
        }
        Ok(Self {
            epoch: f[0].into(),
            request: f[1].into(),
            pid,
            created,
            session,
            image: std::ffi::OsString::from_wide(&units).into(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Epoch {
    phase: String,
    id: String,
    predecessor: String,
    ordinal: u64,
    installation: String,
    package: String,
    request: String,
    service: String,
    agent: String,
    readiness: String,
    owner: String,
    /// The Fan Stop guardian's artifact, which only a package that carries it names.
    guardian: Option<String>,
}
impl Epoch {
    fn parse(bytes: &[u8]) -> io::Result<Self> {
        Self::parse_admitting(bytes, GUARDIAN_ADMITTED)
    }
    fn parse_admitting(bytes: &[u8], guardian: bool) -> io::Result<Self> {
        let recipe = Recipe::of_epoch(bytes, guardian).ok_or_else(deny)?;
        let f = lines(bytes, recipe.epoch_header, recipe.epoch_fields)?;
        let guardian = recipe.has_guardian().then(|| f[11]);
        let ordinal = f[3].parse::<u64>().map_err(|_| deny())?;
        if !matches!(f[0], "Provisional" | "Committed" | "Unresolved" | "Retired")
            || !is_hex(f[1], 32)
            || f[1].bytes().all(|b| b == b'0')
            || !is_hex(f[2], 64)
            || ordinal == 0
            || ordinal > i64::MAX as u64
            || ordinal.to_string() != f[3]
            || !is_hex(f[4], 32)
            || !is_hex(f[5], 64)
            || !is_hex(f[6], 32)
            || !artifact_id(f[7], "service")
            || !artifact_id(f[8], "agent")
            || !is_hex(f[9], 64)
            || !is_hex(f[10], 64)
            || (f[0] == "Committed") == (f[9] == ZERO)
            // A guardian joins only the Service and Agent of its own build.
            || guardian.is_some_and(|id| {
                !artifact_id(id, GUARDIAN) || id[..64] != f[7][..64] || id[..64] != f[8][..64]
            })
        {
            return Err(deny());
        }
        Ok(Self {
            phase: f[0].into(),
            id: f[1].into(),
            predecessor: f[2].into(),
            ordinal,
            installation: f[4].into(),
            package: f[5].into(),
            request: f[6].into(),
            service: f[7].into(),
            agent: f[8].into(),
            readiness: f[9].into(),
            owner: f[10].into(),
            guardian: guardian.map(Into::into),
        })
    }
    fn recipe(&self) -> &'static Recipe {
        Recipe::with_guardian(self.guardian.is_some())
    }
    /// The artifact each role image must be, in the recipe's order.
    fn artifacts(&self) -> impl Iterator<Item = &str> {
        [self.service.as_str(), &self.agent]
            .into_iter()
            .chain(self.guardian.as_deref())
    }
    fn same_origin(&self, other: &Self) -> bool {
        self.id == other.id
            && self.predecessor == other.predecessor
            && self.ordinal == other.ordinal
            && self.installation == other.installation
            && self.package == other.package
            && self.request == other.request
            && self.service == other.service
            && self.agent == other.agent
            && self.owner == other.owner
            && self.guardian == other.guardian
    }
}
fn artifact_id(id: &str, role: &str) -> bool {
    id.len() == 65 + role.len()
        && id.ends_with(&format!("-{role}"))
        && is_hex(&id[..64], 64)
        && &id[..64] != ZERO
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Release {
    schema_version: u32,
    signature_algorithm: String,
    signing_key_curve: String,
    signing_key_id: String,
    installation_id: String,
    sequence: u64,
    channel: String,
    product: String,
    version: String,
    source_revision: String,
    architecture: String,
    minimum_windows_build: u32,
    installer_file_name: String,
    bundle_id: String,
    provider_key: String,
    upgrade_code: String,
    installer_size: u64,
    installer_sha256: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Enrollment {
    schema_version: u32,
    installation_id: String,
    enrolled_account_sid: String,
    deployment_policy_id: String,
    broker_version: String,
    development_signing_key_id: String,
    development_signing_subject_public_key_info_base64: String,
    enrolled_at: String,
    #[serde(default)]
    cpu_voltage_validation_enabled: bool,
}

fn decode64(value: &str) -> io::Result<Vec<u8>> {
    decode64_bounded(value, 4096)
}
/// A package record's fields, with the artifact record of each role image it
/// carries decoded, in the recipe's order. Both production readers take it
/// from [`committed_package`], which checks the bytes against the epoch.
struct PackageRecord<'a> {
    recipe: &'static Recipe,
    fields: Vec<&'a str>,
    artifacts: Vec<Vec<u8>>,
}
fn package_record_admitting(bytes: &[u8], guardian: bool) -> io::Result<PackageRecord<'_>> {
    let recipe = Recipe::of_package(bytes, guardian).ok_or_else(deny)?;
    let fields = lines(bytes, recipe.package_header, recipe.package_fields)?;
    if fields[10] != recipe.name {
        return Err(deny());
    }
    Ok(PackageRecord {
        artifacts: recipe
            .images
            .iter()
            .map(|image| decode64_bounded(fields[image.record_field], MAX_ARTIFACT_RECORD_BASE64))
            .collect::<io::Result<_>>()?,
        recipe,
        fields,
    })
}
/// The package record that `epoch` commits to, of the epoch's own version.
fn committed_package<'a>(bytes: &'a [u8], epoch: &Epoch) -> io::Result<PackageRecord<'a>> {
    committed_package_admitting(bytes, epoch, GUARDIAN_ADMITTED)
}
fn committed_package_admitting<'a>(
    bytes: &'a [u8],
    epoch: &Epoch,
    guardian: bool,
) -> io::Result<PackageRecord<'a>> {
    if digest(bytes) != epoch.package {
        return Err(deny());
    }
    let package = package_record_admitting(bytes, guardian)?;
    if package.recipe != epoch.recipe() {
        return Err(deny());
    }
    Ok(package)
}
/// A package record names the installation of its epoch and exactly the signed
/// release read beside it: manifest, signature, key and installer.
fn require_release_binding(
    f: &[&str],
    installation: &str,
    release: &Release,
    manifest: &[u8],
    signature: &[u8],
) -> io::Result<()> {
    if f[0] != release.channel
        || f[1] != installation
        || f[1] != release.installation_id.replace('-', "")
        || f[2] != release.installer_sha256
        || f[3] != release.installer_size.to_string()
        || f[4] != digest(manifest)
        || f[5] != digest(signature)
        || f[6] != release.signing_key_id
    {
        return Err(deny());
    }
    Ok(())
}
/// The digest roles.bin lists for each role image, in the recipe's order.
fn role_digests(inventory: &[u8], recipe: &Recipe, release: &Release) -> io::Result<Vec<[u8; 32]>> {
    let build = inventory
        .strip_prefix(recipe.inventory_header)
        .filter(|rest| rest.len() == 28 + 32 * recipe.images.len())
        .ok_or_else(deny)?;
    if hex(&build[..20]) != release.source_revision {
        return Err(deny());
    }
    let version = TrustDomain::named(&release.channel)
        .and_then(|domain| domain.version_words(&release.version))
        .ok_or_else(deny)?;
    if build[20..28] != *version.map(u16::to_le_bytes).as_flattened() {
        return Err(deny());
    }
    let digests = build[28..].as_chunks().0.to_vec();
    if (1..digests.len()).any(|i| digests[i..].contains(&digests[i - 1])) {
        return Err(deny());
    }
    Ok(digests)
}
/// Each role image is the one its artifact record, the inventory and the
/// epoch name, and all of them come from one package version.
fn require_role_images(
    package: &PackageRecord<'_>,
    images: &[Vec<u8>],
    digests: &[[u8; 32]],
    epoch: &Epoch,
    release: &Release,
) -> io::Result<()> {
    let recipe = package.recipe;
    if recipe != epoch.recipe()
        || images.len() != recipe.images.len()
        || digests.len() != images.len()
    {
        return Err(deny());
    }
    for (((role, record), (image, listed)), artifact) in recipe
        .images
        .iter()
        .zip(&package.artifacts)
        .zip(images.iter().zip(digests))
        .zip(epoch.artifacts())
    {
        if inspect_artifact(record, image, role.role, release)? != artifact
            || listed[..] != Sha256::digest(image)[..]
        {
            return Err(deny());
        }
    }
    Ok(())
}
fn decode64_bounded(value: &str, maximum: usize) -> io::Result<Vec<u8>> {
    if value.is_empty() || !value.len().is_multiple_of(4) || value.len() > maximum {
        return Err(deny());
    }
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    for (i, group) in value.as_bytes().as_chunks::<4>().0.iter().enumerate() {
        let mut v = [0u32; 4];
        let mut pad = 0;
        for j in 0..4 {
            if group[j] == b'=' {
                if j < 2 {
                    return Err(deny());
                }
                pad += 1;
            } else {
                if pad != 0 {
                    return Err(deny());
                }
                v[j] = alphabet
                    .iter()
                    .position(|&c| c == group[j])
                    .ok_or_else(deny)? as u32;
            }
        }
        if pad > 2
            || pad > 0 && i + 1 != value.len() / 4
            || pad == 1 && v[2] & 3 != 0
            || pad == 2 && v[1] & 15 != 0
        {
            return Err(deny());
        }
        let n = v[0] << 18 | v[1] << 12 | v[2] << 6 | v[3];
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Ok(out)
}

// CNG verification only: no certificate store, trust provisioning, network, or
// key generation. The key is acquired from fixed protected owner enrollment.
fn verify_p256(spki: &[u8], signature: &[u8], hash: &[u8; 32]) -> io::Result<()> {
    const PREFIX: &[u8] = &[
        0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08,
        0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00, 0x04,
    ];
    if spki.len() != 91 || !spki.starts_with(PREFIX) || signature.len() != 64 {
        return Err(deny());
    }
    let mut algorithm = std::ptr::null_mut();
    // SAFETY: fixed CNG algorithm, valid output and static UTF-16 identifier.
    if unsafe {
        BCryptOpenAlgorithmProvider(
            &mut algorithm,
            BCRYPT_ECDSA_P256_ALGORITHM,
            std::ptr::null(),
            0,
        )
    } < 0
    {
        return Err(deny());
    }
    struct Algorithm(BCRYPT_ALG_HANDLE);
    impl Drop for Algorithm {
        fn drop(&mut self) {
            unsafe {
                BCryptCloseAlgorithmProvider(self.0, 0);
            }
        }
    }
    let algorithm = Algorithm(algorithm);
    let mut blob = Vec::from(BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes());
    blob.extend_from_slice(&32u32.to_le_bytes());
    blob.extend_from_slice(&spki[PREFIX.len()..]);
    let mut key = std::ptr::null_mut();
    // SAFETY: bounded ECCPUBLICBLOB contains exactly the P-256 X/Y coordinates.
    if unsafe {
        BCryptImportKeyPair(
            algorithm.0,
            std::ptr::null_mut(),
            BCRYPT_ECCPUBLIC_BLOB,
            &mut key,
            blob.as_ptr(),
            blob.len() as u32,
            0,
        )
    } < 0
    {
        return Err(deny());
    }
    struct Key(BCRYPT_KEY_HANDLE);
    impl Drop for Key {
        fn drop(&mut self) {
            unsafe {
                BCryptDestroyKey(self.0);
            }
        }
    }
    let key = Key(key);
    // SAFETY: fixed hash and P1363 signature sizes; retained algorithm/key lifetime.
    if unsafe {
        BCryptVerifySignature(
            key.0,
            std::ptr::null(),
            hash.as_ptr(),
            32,
            signature.as_ptr(),
            64,
            0,
        )
    } < 0
    {
        return Err(deny());
    }
    Ok(())
}

fn authenticate(enrollment: &[u8], manifest: &[u8], signature: &[u8]) -> io::Result<Release> {
    if enrollment.len() > 2048 || manifest.len() > 4096 {
        return Err(deny());
    }
    let e: Enrollment = serde_json::from_slice(enrollment).map_err(|_| deny())?;
    if e.schema_version != 1
        || e.enrolled_account_sid.is_empty()
        || e.deployment_policy_id.is_empty()
        || e.broker_version.is_empty()
        || e.enrolled_at.is_empty()
    {
        return Err(deny());
    }
    authenticate_key(
        TrustDomain::LocalDev,
        &e.installation_id,
        &e.development_signing_key_id,
        &e.development_signing_subject_public_key_info_base64,
        manifest,
        signature,
    )
}
/// `spki64` is the key that `domain` trusts, whose digest is `key`.
fn authenticate_key(
    domain: TrustDomain,
    installation: &str,
    key: &str,
    spki64: &str,
    manifest: &[u8],
    signature: &[u8],
) -> io::Result<Release> {
    if manifest.len() > 4096 {
        return Err(Refusal::Manifest.into());
    }
    let r: Release = serde_json::from_slice(manifest).map_err(|_| Refusal::Manifest)?;
    if TrustDomain::named(&r.channel).is_some_and(|other| other != domain) {
        return Err(Refusal::OtherDomain.into());
    }
    if !domain.admits_installation(&r.installation_id)
        || r.schema_version != 1
        || r.channel != domain.name()
        || r.product != "OpenBlade"
        || r.signature_algorithm != "ECDSA-P256-SHA256-P1363"
        || r.signing_key_curve != "P-256"
        || r.architecture != "x64"
        || r.minimum_windows_build != 26100
        || r.installer_file_name != "OpenBlade-Setup.exe"
        || r.bundle_id != "OSSBlade.OpenBlade"
        || r.provider_key != "OSSBlade.OpenBlade"
        || r.upgrade_code != "FF859CA9-D69F-4995-A2AD-69E540E45724"
        || r.sequence == 0
        || r.sequence > i64::MAX as u64
        || r.installer_size == 0
        || r.installer_size > 1024 * 1024 * 1024
        || !is_hex(&r.installer_sha256, 64)
        || !is_hex(&r.source_revision, 40)
        || domain.version_words(&r.version).is_none()
        || serde_json::to_vec(&r).map_err(|_| Refusal::Manifest)? != manifest
    {
        return Err(Refusal::Manifest.into());
    }
    if installation != r.installation_id {
        return Err(Refusal::Installation.into());
    }
    let spki = decode64(spki64).map_err(|_| Refusal::Record)?;
    if key != digest(&spki) {
        return Err(Refusal::Record.into());
    }
    if r.signing_key_id != key {
        return Err(Refusal::Key.into());
    }
    let mut hash = Sha256::new();
    hash.update(domain.signed_prefix());
    hash.update(manifest);
    verify_p256(&spki, signature, &hash.finalize().into()).map_err(|_| Refusal::Signature)?;
    Ok(r)
}

fn authenticate_bound_projection(
    projection: &[u8],
    expected: &str,
    manifest: &[u8],
    signature: &[u8],
) -> io::Result<Release> {
    if digest(projection) != expected {
        return Err(deny());
    }
    authenticate_projection(projection, RELEASE_KEYS, manifest, signature)
}
/// Authenticates a release in the domain its projection names. A LocalDev
/// projection brings its key, which its protected custody vouches for. A
/// Release one must be the projection of one of `release_keys`: production
/// passes the built-in list, and only tests pass another.
fn authenticate_projection(
    projection: &[u8],
    release_keys: &[&str],
    manifest: &[u8],
    signature: &[u8],
) -> io::Result<Release> {
    let f = lines(projection, "OpenBlade.NativeVerification.v1", 6).map_err(|_| Refusal::Record)?;
    if f[0] == TrustDomain::Release.name() {
        // Only here is the built-in list read, so a mistake in it cannot stop
        // a LocalDev package.
        let (key, spki) = trusted_keys(release_keys)
            .and_then(|keys| {
                keys.into_iter()
                    .find(|(key, spki)| release_projection(key, spki) == projection)
            })
            .ok_or(Refusal::Record)?;
        return authenticate_key(
            TrustDomain::Release,
            RELEASE_INSTALLATION,
            &key,
            spki,
            manifest,
            signature,
        );
    }
    if f[0] != TrustDomain::LocalDev.name()
        || !TrustDomain::LocalDev.admits_installation(f[1])
        || f[2].is_empty()
        || !is_hex(f[3], 64)
        || !is_hex(f[5], 64)
    {
        return Err(Refusal::Record.into());
    }
    // Custody is checked by the fixed protected generation reader before this
    // crypto function. An adjacent key alone is never a trust root.
    authenticate_key(TrustDomain::LocalDev, f[1], f[3], f[4], manifest, signature)
}

// Exact .obid payload in a fully verified native PE. Geometry is checked again;
// this never substitutes for inspect_artifact's full digest/role/target mapping.
fn compiled_record(image: &[u8]) -> io::Result<&[u8]> {
    let u16at = |o: usize| -> io::Result<usize> {
        Ok(u16::from_le_bytes(
            image
                .get(o..o + 2)
                .ok_or_else(deny)?
                .try_into()
                .map_err(|_| deny())?,
        ) as usize)
    };
    let u32at = |o: usize| -> io::Result<usize> {
        Ok(u32::from_le_bytes(
            image
                .get(o..o + 4)
                .ok_or_else(deny)?
                .try_into()
                .map_err(|_| deny())?,
        ) as usize)
    };
    let pe = u32at(60)?;
    let sections = pe.checked_add(24 + u16at(pe + 20)?).ok_or_else(deny)?;
    let mut result = None;
    for n in 0..u16at(pe + 6)? {
        let o = sections + 40 * n;
        if image.get(o..o + 8) == Some(b".obid\0\0\0") {
            if result.is_some() {
                return Err(deny());
            }
            let size = u32at(o + 8)?;
            let raw = u32at(o + 20)?;
            if size == 0 || size > MAX_IDENTITY_BYTES {
                return Err(deny());
            }
            result = image.get(raw..raw.checked_add(size).ok_or_else(deny)?);
        }
    }
    result.ok_or_else(deny)
}

const GUARDIAN_HOST: &str = "service-fan-stop-guardian-host-v1";
const GUARDIAN_FEATURES: &str =
    "driver-api-trust,service-fan-stop-guardian-host-v1,service-fan-stop-guardian-v1";

// This contract is authenticated transitively by signed package -> exact PE ->
// .obid. Neither an incoming image nor a policy label grants old-epoch rights.
fn capabilities(schema: u8, role: &str, features: &str, value: &str) -> io::Result<()> {
    if role == GUARDIAN {
        // The one build this role has: Cargo's feature closure of the host
        // feature, and the capability build.rs records for it. The other two
        // roles refuse the guardian's features below, so its image fits
        // neither of their slots.
        return if schema == 2 && features == GUARDIAN_FEATURES && value == GUARDIAN_HOST {
            Ok(())
        } else {
            Err(deny())
        };
    }
    let features: Vec<_> = features.split(',').collect();
    let has = |name| features.contains(&name);
    let metadata = has("service-metadata-only-v1");
    let hardware = has("service-hardware-compile-check");
    let firmware = has("firmware-performance-compile-check");
    let observation = has("service-mailbox-observation-v1");
    let mutation = has("service-thermal-mutation-v1");
    let fan = has("service-fan-mutation-v2");
    let battery = has("service-battery-policy-v1");
    let temporary = has("service-temporary-charge-v1");
    let agent_battery = has("agent-battery-report-v1");
    let agent_display = has("agent-display-query-v1");
    let agent_write = has("agent-display-brightness-write-v1");
    let agent_hdr = has("agent-display-hdr-write-v1");
    let agent_refresh = has("agent-display-refresh-write-v1");
    let agent_color = has("agent-display-color-write-v1");
    let agent_profile = has("agent-display-profile-apply-v1");
    let agent_gpu = has("agent-gpu-v1");
    // Keyboard Driver-mode ownership writes 00/04, which no admitted
    // composition sends, and its low-power release and D1 fan handback are a
    // later slice. Refuse its feature and its capability marker by name,
    // before the read and trigger features built with it, until a stage admits
    // it (docs/windows-rust-development-service.md).
    const DRIVER_OWNER: &str = "service-keyboard-driver-mode-v1";
    if has(DRIVER_OWNER)
        || value
            .split(',')
            .any(|capability| capability == DRIVER_OWNER)
    {
        return Err(deny());
    }
    // GPU clock tuning writes NVIDIA driver state through NVML, the display
    // driver package's implementation admitted by the Service's driver-trust
    // gate (`nvml_library`). Refuse its feature and its capability marker by
    // name, before the triggers it extends, until a packaging stage admits
    // it (docs/windows-native-thermal-mutation.md).
    const GPU_CLOCK_TUNING: &str = "service-gpu-clock-tuning-v1";
    if has(GPU_CLOCK_TUNING)
        || value
            .split(',')
            .any(|capability| capability == GPU_CLOCK_TUNING)
    {
        return Err(deny());
    }
    // Maintain-desired-state convergence writes without a request. Refuse its
    // feature and its capability marker by name, before the triggers it
    // extends, until a packaging stage admits it.
    const THERMAL_CONVERGENCE: &str = "service-thermal-convergence-v1";
    if has(THERMAL_CONVERGENCE)
        || value
            .split(',')
            .any(|capability| capability == THERMAL_CONVERGENCE)
    {
        return Err(deny());
    }
    // Automatic reconciliation of saved intent is not admitted for packaging:
    // refuse its feature and its capability marker by name, whatever else the
    // record claims, until a packaging stage admits it (with the low-power
    // gate and transaction-pool reclamation it still lacks).
    const PROFILE_TRIGGERS: &str = "service-profile-triggers-v1";
    if has(PROFILE_TRIGGERS)
        || value
            .split(',')
            .any(|capability| capability == PROFILE_TRIGGERS)
    {
        return Err(deny());
    }
    // The periodic adapter classification reconciles saved intent when it
    // finds another adapter. No packaging stage has admitted it: refuse its
    // feature and its capability marker by name.
    const POWER_OBSERVATION: &str = "service-power-observation-v1";
    if has(POWER_OBSERVATION)
        || value
            .split(',')
            .any(|capability| capability == POWER_OBSERVATION)
    {
        return Err(deny());
    }
    // The Fan Stop guardian owner holds InpOut and the duty session in its
    // own process (`fan_stop_process`); the library refuses to build it
    // beside either entry. Refuse the features of the owner and of its
    // process, and their markers, by name too, so no record can carry them
    // into a package.
    const FAN_STOP_GUARDIAN: [&str; 2] = ["service-fan-stop-guardian-v1", GUARDIAN_HOST];
    if FAN_STOP_GUARDIAN
        .iter()
        .any(|&name| has(name) || value.split(',').any(|capability| capability == name))
    {
        return Err(deny());
    }
    // The Service's guardian client launches the guardian process and
    // delegates the control hardware to it for an owned Stop. No packaging
    // stage has admitted it: refuse its feature and its capability marker by
    // name, before the Fan Stop it extends.
    const FAN_STOP_CLIENT: &str = "service-fan-stop-guardian-client-v1";
    if has(FAN_STOP_CLIENT)
        || value
            .split(',')
            .any(|capability| capability == FAN_STOP_CLIENT)
    {
        return Err(deny());
    }
    // The firmware compatibility override saves the user's configuration
    // aggregate, which no packaging stage has admitted a native Service to
    // write. Refuse its feature and its capability marker by name, before the
    // Fan Stop and profile store it extends.
    const FIRMWARE_OVERRIDE: &str = "service-firmware-override-v1";
    if has(FIRMWARE_OVERRIDE)
        || value
            .split(',')
            .any(|capability| capability == FIRMWARE_OVERRIDE)
    {
        return Err(deny());
    }
    // Fan Stop is served with its guardian unavailable: it stores settings
    // and refuses Stop. No packaging stage has admitted it, so refuse its
    // feature and its capability marker by name, before the profiles it
    // extends (docs/windows-rust-development-service.md).
    const FAN_STOP: &str = "service-fan-stop-v1";
    if has(FAN_STOP) || value.split(',').any(|capability| capability == FAN_STOP) {
        return Err(deny());
    }
    // No packaging stage has admitted a Service that serves updateProfiles.
    // Refuse the feature and the capability by name, whatever else the
    // record claims, rather than rely on the expected string below.
    const PROFILES: &str = "service-profiles-v1";
    if has(PROFILES) || value.split(',').any(|capability| capability == PROFILES) {
        return Err(deny());
    }
    // The read-only keyboard Driver mode sends a command no admitted
    // composition sends. The transaction pool that blocked it is reclaimed
    // now, but admitting it is a separate packaging decision: refuse its
    // feature and its capability marker by name until a stage admits it
    // (docs/windows-rust-development-service.md).
    const DRIVER_MODE: &str = "service-keyboard-driver-mode-read-v1";
    if has(DRIVER_MODE) || value.split(',').any(|capability| capability == DRIVER_MODE) {
        return Err(deny());
    }
    // The live-reading read sends the 0D/88 fan speed queries, which no
    // admitted composition sends, and adds Windows battery reads. Refuse its
    // feature and marker by name until a stage admits it
    // (docs/windows-rust-development-service.md).
    const LIVE_READINGS: &str = "service-live-readings-v1";
    if has(LIVE_READINGS)
        || value
            .split(',')
            .any(|capability| capability == LIVE_READINGS)
    {
        return Err(deny());
    }
    // The diagnostic export answers with an archive of the caller-projected
    // status, no admitted composition serves it, and admitting it is a
    // separate packaging decision. Refuse its feature and marker by name
    // (docs/windows-rust-development-service.md).
    const DIAGNOSTICS_EXPORT: &str = "service-diagnostics-export-v1";
    if has(DIAGNOSTICS_EXPORT)
        || value
            .split(',')
            .any(|capability| capability == DIAGNOSTICS_EXPORT)
    {
        return Err(deny());
    }
    // The performance shortcut writes a thermal preset no packaged request
    // names, and its preview publishes status without the operation gate.
    // Admitting them is a separate packaging decision. Refuse the feature
    // and its marker by name (docs/windows-rust-development-service.md).
    const PERFORMANCE_SHORTCUT: &str = "service-performance-shortcut-v1";
    if has(PERFORMANCE_SHORTCUT)
        || value
            .split(',')
            .any(|capability| capability == PERFORMANCE_SHORTCUT)
    {
        return Err(deny());
    }
    // The HyperBoost exit to a battery preset writes managed's restore pair
    // in HyperBoost, which has no capture evidence on battery. Admitting it
    // is a separate packaging decision. Refuse the feature and its marker by
    // name (docs/windows-rust-development-service.md).
    const HYPERBOOST_EXIT: &str = "service-thermal-hyperboost-exit-v1";
    if has(HYPERBOOST_EXIT)
        || value
            .split(',')
            .any(|capability| capability == HYPERBOOST_EXIT)
    {
        return Err(deny());
    }
    // Owned HyperBoost writes the enable pair, and its rows (destination 100)
    // need a managed handback no packaged pairing has been reviewed with.
    // Admitting it is a separate packaging decision. Refuse the feature and
    // its marker by name (docs/windows-rust-development-service.md).
    const HYPERBOOST: &str = "service-hyperboost-v1";
    if has(HYPERBOOST) || value.split(',').any(|capability| capability == HYPERBOOST) {
        return Err(deny());
    }
    // The manual fan curve loop writes per-channel fan targets from host
    // temperature samples every second, under the v4 fan journal record no
    // packaged reader has been reviewed with. Admitting it is a separate
    // packaging decision. Refuse the feature and its marker by name
    // (docs/windows-rust-native-fans.md).
    const FAN_CURVE: &str = "service-fan-curve-v1";
    if has(FAN_CURVE) || value.split(',').any(|capability| capability == FAN_CURVE) {
        return Err(deny());
    }
    // The cooling pad writes a second USB device, the RC21-0230, and keeps its
    // restoration state in its own machine directory, which no packaged
    // handback has been reviewed with. Admitting it is a separate packaging
    // decision. Refuse the feature and its marker by name
    // (docs/windows-native-cooling-pad.md).
    const COOLING_PAD: &str = "service-cooling-pad-v1";
    const COOLING_PAD_REFUSAL: &str = "the cooling pad is not admitted for packaging";
    if has(COOLING_PAD) || value.split(',').any(|capability| capability == COOLING_PAD) {
        return Err(paths::denied(COOLING_PAD_REFUSAL));
    }
    // Keyboard lighting writes the 03/03, 03/00 and 03/02 setters, which no
    // admitted composition sends, and its attended RZ09-0581 validation is
    // outstanding. Admitting it is a separate packaging decision. Refuse the
    // feature and its marker by name (docs/windows-native-lighting.md).
    const LIGHTING: &str = "service-lighting-v1";
    if has(LIGHTING) || value.split(',').any(|capability| capability == LIGHTING) {
        return Err(deny());
    }
    // The keyboard lighting policy saves the lighting control mode and
    // serves the lighting refusal ladders over the lighting composition,
    // which packaging has not admitted. Admitting it is a separate packaging
    // decision. Refuse the feature and its marker by name
    // (docs/windows-native-lighting.md).
    const LIGHTING_POLICY: &str = "service-lighting-policy-v1";
    if has(LIGHTING_POLICY)
        || value
            .split(',')
            .any(|capability| capability == LIGHTING_POLICY)
    {
        return Err(deny());
    }
    // The host-rendered keyboard effects draw Reactive, Ripple, the session
    // frames and imported sequences through the lighting composition, which
    // packaging has not admitted, and their attended RZ09-0581 validation is
    // outstanding. Admitting them is a separate packaging decision. Refuse
    // the feature and its marker by name (docs/windows-native-lighting.md).
    const LIGHTING_EFFECTS: &str = "service-lighting-effects-v2";
    const LIGHTING_EFFECTS_REFUSAL: &str =
        "host-rendered keyboard lighting effects are not admitted for packaging";
    if has(LIGHTING_EFFECTS)
        || value
            .split(',')
            .any(|capability| capability == LIGHTING_EFFECTS)
    {
        return Err(paths::denied(LIGHTING_EFFECTS_REFUSAL));
    }
    // The host lighting input feeds key pulses, ambient and audio-meter frames
    // and the playback mute overlay into those effects through persistent
    // stream connections, which packaging has not admitted, and its attended
    // RZ09-0581 validation is outstanding. Refuse the feature and its marker
    // by name (docs/windows-native-lighting.md).
    const LIGHTING_INPUT: &str = "service-lighting-input-v1";
    const LIGHTING_INPUT_REFUSAL: &str = "host lighting input is not admitted for packaging";
    if has(LIGHTING_INPUT)
        || value
            .split(',')
            .any(|capability| capability == LIGHTING_INPUT)
    {
        return Err(paths::denied(LIGHTING_INPUT_REFUSAL));
    }
    // The lighting ownership and restore writes lighting automatically from
    // the origin tick, beside a competing controller when the user's override
    // policy is on and while the console session is locked, which packaging
    // has not admitted, and its attended RZ09-0581 validation is outstanding.
    // Refuse the feature and its marker by name (docs/windows-native-lighting.md).
    const LIGHTING_RESTORE: &str = "service-lighting-restore-v1";
    const LIGHTING_RESTORE_REFUSAL: &str =
        "lighting ownership and restore is not admitted for packaging";
    if has(LIGHTING_RESTORE)
        || value
            .split(',')
            .any(|capability| capability == LIGHTING_RESTORE)
    {
        return Err(paths::denied(LIGHTING_RESTORE_REFUSAL));
    }
    // The Windows Dynamic Lighting advisory publishes what the unadmitted Agent
    // role reports, over the lighting policy composition, which packaging has
    // not admitted either. Refuse the feature and its marker by name
    // (docs/windows-native-lighting.md).
    const DYNAMIC_LIGHTING: &str = "service-dynamic-lighting-v1";
    const DYNAMIC_LIGHTING_REFUSAL: &str =
        "the Windows Dynamic Lighting advisory is not admitted for packaging";
    if has(DYNAMIC_LIGHTING)
        || value
            .split(',')
            .any(|capability| capability == DYNAMIC_LIGHTING)
    {
        return Err(paths::denied(DYNAMIC_LIGHTING_REFUSAL));
    }
    // The special-key binding capability only publishes managed's ReadWrite
    // and slot set with the lighting composition, which packaging has not
    // admitted, and the Agent role that reads it is refused too. Refuse the
    // feature and its marker by name (docs/windows-native-service-special-keys.md).
    const SPECIAL_KEY_BINDINGS: &str = "service-special-key-bindings-v1";
    const SPECIAL_KEY_BINDINGS_REFUSAL: &str =
        "the special-key binding capability is not admitted for packaging";
    if has(SPECIAL_KEY_BINDINGS)
        || value
            .split(',')
            .any(|capability| capability == SPECIAL_KEY_BINDINGS)
    {
        return Err(paths::denied(SPECIAL_KEY_BINDINGS_REFUSAL));
    }
    // The one-shot laptop controls write the 0F/18, 02/06, 00/08 and 18/04
    // setters, which no admitted composition sends, and their attended
    // RZ09-0581 validation is outstanding. Their pending record has no
    // managed handback either: the native handback document's families are
    // performance, HyperBoost, fan, battery and temporary charge
    // (`WindowsNativeHandback.cs`), and managed reads its own record, not
    // native's, so a pending one-shot entry would be lost at a handback.
    // Admitting them needs that family in managed first, then a separate
    // packaging decision. Refuse the feature and its marker by name
    // (docs/windows-rust-development-service.md).
    const ONE_SHOT: &str = "service-one-shot-laptop-controls-v1";
    if has(ONE_SHOT) || value.split(',').any(|capability| capability == ONE_SHOT) {
        return Err(deny());
    }
    // Display-brightness input submits RzCommon input IOCTLs that have no
    // readback and no capture evidence. Admitting it is a separate packaging
    // decision. Refuse the feature and its marker by name
    // (docs/windows-rust-development-service.md).
    const BRIGHTNESS_HID: &str = "service-brightness-hid-usage-v1";
    if has(BRIGHTNESS_HID)
        || value
            .split(',')
            .any(|capability| capability == BRIGHTNESS_HID)
    {
        return Err(deny());
    }
    // The lifecycle operations: the Tray's shutdown stops the Service, and
    // the Session Agent's power relay answers suspend and resume reports.
    // Neither has an attended validation. Admitting them is a separate
    // packaging decision. Refuse each feature and its marker by name
    // (docs/windows-rust-development-service.md).
    for lifecycle in [
        "service-lifecycle-shutdown-v1",
        "service-session-power-relay-v1",
    ] {
        if has(lifecycle) || value.split(',').any(|capability| capability == lifecycle) {
            return Err(deny());
        }
    }
    // The application-context reporter is not admitted for packaging either:
    // refuse its feature and its capability marker by name, whatever else the
    // record claims, until a packaging stage admits both.
    // That stage must also pair the reporter with a Service built with
    // service-thermal-mutation-v1, which alone serves reportApplicationContext;
    // see docs/windows-native-agent-application-reporter.md.
    const REPORTER: &str = "agent-application-reporter-v1";
    const REPORTER_MARKER: &str = "session-application-reporter-v1";
    if has(REPORTER)
        || value
            .split(',')
            .any(|capability| capability == REPORTER || capability == REPORTER_MARKER)
    {
        return Err(deny());
    }
    // The function-row hook is not admitted for packaging: refuse its feature
    // and its capability marker by name until a stage admits the role; see
    // docs/windows-native-agent-function-row.md.
    const FUNCTION_ROW: &str = "agent-function-row-v1";
    const FUNCTION_ROW_MARKER: &str = "session-function-row-v1";
    if has(FUNCTION_ROW)
        || value
            .split(',')
            .any(|capability| capability == FUNCTION_ROW || capability == FUNCTION_ROW_MARKER)
    {
        return Err(deny());
    }
    // Display automation writes without a request, so it is not admitted for
    // packaging either: refuse its feature and its capability marker by name
    // until a stage admits it; see docs/windows-native-agent-display-automation.md.
    const AUTOMATION: &str = "agent-display-automation-v1";
    const AUTOMATION_MARKER: &str = "session-display-automation-v1";
    if has(AUTOMATION)
        || value
            .split(',')
            .any(|capability| capability == AUTOMATION || capability == AUTOMATION_MARKER)
    {
        return Err(deny());
    }
    // Power-mode automation changes the user's Windows power mode without a
    // request, so it is refused by feature and marker until a stage admits
    // it; see docs/windows-native-agent-power-mode-automation.md.
    const POWER_MODE: &str = "agent-power-mode-automation-v1";
    const POWER_MODE_MARKER: &str = "session-power-mode-automation-v1";
    if has(POWER_MODE)
        || value
            .split(',')
            .any(|capability| capability == POWER_MODE || capability == POWER_MODE_MARKER)
    {
        return Err(deny());
    }
    // The session power relay reports to a Service operation no native
    // Service serves yet, so it is refused by feature and marker until a
    // stage pairs both; see docs/windows-native-agent-session-power-relay.md.
    const POWER_RELAY: &str = "agent-session-power-relay-v1";
    const POWER_RELAY_MARKER: &str = "session-power-relay-v1";
    if has(POWER_RELAY)
        || value
            .split(',')
            .any(|capability| capability == POWER_RELAY || capability == POWER_RELAY_MARKER)
    {
        return Err(deny());
    }
    // Lighting suppression sends the user's idle and display edges to the
    // Service. No stage selects it yet, so it is refused by feature and marker
    // (docs/windows-native-agent-lighting-policy.md).
    const AGENT_LIGHTING_POLICY: &str = "agent-lighting-policy-v1";
    const AGENT_LIGHTING_POLICY_MARKER: &str = "session-lighting-policy-v1";
    if has(AGENT_LIGHTING_POLICY)
        || value.split(',').any(|capability| {
            capability == AGENT_LIGHTING_POLICY || capability == AGENT_LIGHTING_POLICY_MARKER
        })
    {
        return Err(deny());
    }
    // Lighting input sends the playback mute state and the ambient and audio
    // meter frames to the Service. No stage selects it yet, so it is refused by
    // feature and marker (docs/windows-native-agent-lighting-input.md).
    const AGENT_LIGHTING_INPUT: &str = "agent-lighting-input-v1";
    const AGENT_LIGHTING_INPUT_MARKER: &str = "session-lighting-input-v1";
    if has(AGENT_LIGHTING_INPUT)
        || value.split(',').any(|capability| {
            capability == AGENT_LIGHTING_INPUT || capability == AGENT_LIGHTING_INPUT_MARKER
        })
    {
        return Err(deny());
    }
    // Key-triggered lighting observes the internal keyboard's key presses and
    // sends them to the Service as reactive key pulses. No stage selects it yet,
    // so it is refused by feature and marker
    // (docs/windows-native-agent-lighting-reactive.md).
    const AGENT_LIGHTING_REACTIVE: &str = "agent-lighting-reactive-v1";
    const AGENT_LIGHTING_REACTIVE_MARKER: &str = "session-lighting-reactive-v1";
    if has(AGENT_LIGHTING_REACTIVE)
        || value.split(',').any(|capability| {
            capability == AGENT_LIGHTING_REACTIVE || capability == AGENT_LIGHTING_REACTIVE_MARKER
        })
    {
        return Err(deny());
    }
    // The microphone mute indicator sends the capture endpoints' mute state to
    // the Service as a one-shot laptop control. No stage selects it yet, so it
    // is refused by feature and marker
    // (docs/windows-native-agent-microphone-mute.md).
    const AGENT_MICROPHONE_MUTE: &str = "agent-microphone-mute-v1";
    const AGENT_MICROPHONE_MUTE_MARKER: &str = "session-microphone-mute-v1";
    if has(AGENT_MICROPHONE_MUTE)
        || value.split(',').any(|capability| {
            capability == AGENT_MICROPHONE_MUTE || capability == AGENT_MICROPHONE_MUTE_MARKER
        })
    {
        return Err(deny());
    }
    // The Dynamic Lighting observation sends the user's Windows switch and the
    // laptop's LampArray presence to the Service as an advisory. No stage
    // selects it yet, so it is refused by feature and marker
    // (docs/windows-native-agent-dynamic-lighting.md).
    const AGENT_DYNAMIC_LIGHTING: &str = "agent-dynamic-lighting-v1";
    const AGENT_DYNAMIC_LIGHTING_MARKER: &str = "session-dynamic-lighting-v1";
    if has(AGENT_DYNAMIC_LIGHTING)
        || value.split(',').any(|capability| {
            capability == AGENT_DYNAMIC_LIGHTING || capability == AGENT_DYNAMIC_LIGHTING_MARKER
        })
    {
        return Err(deny());
    }
    // The special keys read the per-user binding file and run a bound key's
    // action as typed Service requests the Service already serves. Their input
    // stage is unfinished and the native Service admits no key, so no stage
    // selects them: they are refused by feature and marker
    // (docs/windows-native-agent-special-keys.md).
    const AGENT_SPECIAL_KEYS: &str = "agent-special-keys-v1";
    const AGENT_SPECIAL_KEYS_MARKER: &str = "session-special-keys-v1";
    if has(AGENT_SPECIAL_KEYS)
        || value.split(',').any(|capability| {
            capability == AGENT_SPECIAL_KEYS || capability == AGENT_SPECIAL_KEYS_MARKER
        })
    {
        return Err(deny());
    }
    // The performance shortcuts stage a performance override for a key press
    // as typed Service requests. No stage selects them yet, so they are
    // refused by feature and marker
    // (docs/windows-native-agent-performance-shortcut.md).
    const AGENT_PERFORMANCE_SHORTCUT: &str = "agent-performance-shortcut-v1";
    const AGENT_PERFORMANCE_SHORTCUT_MARKER: &str = "session-performance-shortcut-v1";
    if has(AGENT_PERFORMANCE_SHORTCUT)
        || value.split(',').any(|capability| {
            capability == AGENT_PERFORMANCE_SHORTCUT
                || capability == AGENT_PERFORMANCE_SHORTCUT_MARKER
        })
    {
        return Err(deny());
    }
    // SnapTap on the Windows-hook backend runs its own A/D low-level hook on
    // the exact SnapTap profiles. Its Razer-driver backend is unfinished, so
    // no stage selects it: it is refused by feature and marker
    // (docs/windows-native-agent-snap-tap.md).
    const AGENT_SNAP_TAP: &str = "agent-snap-tap-windows-v1";
    const AGENT_SNAP_TAP_MARKER: &str = "session-snap-tap-windows-v1";
    if has(AGENT_SNAP_TAP)
        || value
            .split(',')
            .any(|capability| capability == AGENT_SNAP_TAP || capability == AGENT_SNAP_TAP_MARKER)
    {
        return Err(deny());
    }
    // SnapTap's Razer-driver backend runs a helper and a worker process of
    // the Agent image that subscribe the installed keyboard driver. It is
    // unfinished, so it is refused by feature and marker
    // (docs/windows-native-agent-snap-tap.md).
    const AGENT_SNAP_TAP_DRIVER: &str = "agent-snap-tap-driver-v1";
    const AGENT_SNAP_TAP_DRIVER_MARKER: &str = "session-snap-tap-driver-v1";
    if has(AGENT_SNAP_TAP_DRIVER)
        || value.split(',').any(|capability| {
            capability == AGENT_SNAP_TAP_DRIVER || capability == AGENT_SNAP_TAP_DRIVER_MARKER
        })
    {
        return Err(deny());
    }
    // The THX audio endpoint (stage 1: reads only) loads a vendor client in
    // a helper process of the Agent image. Its stages are unfinished, so it
    // is refused by feature and marker (docs/windows-native-agent-thx-audio.md).
    const AGENT_THX_AUDIO: &str = "agent-thx-audio-v1";
    const AGENT_THX_AUDIO_MARKER: &str = "session-thx-audio-v1";
    if has(AGENT_THX_AUDIO)
        || value
            .split(',')
            .any(|capability| capability == AGENT_THX_AUDIO || capability == AGENT_THX_AUDIO_MARKER)
    {
        return Err(deny());
    }
    if (agent_write || agent_hdr || agent_refresh || agent_color) && !agent_display {
        return Err(deny());
    }
    // The profile composes every reviewed display write.
    if agent_profile && !(agent_write && agent_hdr && agent_refresh && agent_color) {
        return Err(deny());
    }
    if (agent_battery
        || agent_display
        || agent_write
        || agent_hdr
        || agent_refresh
        || agent_color
        || agent_profile
        || agent_gpu)
        && !has("native-agent-entry-compile-check")
    {
        return Err(deny());
    }
    if temporary && !battery {
        return Err(deny());
    }
    if battery && !fan {
        return Err(deny());
    }
    if fan && !mutation {
        return Err(deny());
    }
    if mutation && (!observation || !has("controller-admission-compile-check")) {
        return Err(deny());
    }
    if observation && (!hardware || metadata) {
        return Err(deny());
    }
    if schema == 1 {
        return if metadata
            || hardware
            || agent_battery
            || agent_display
            || agent_write
            || agent_hdr
            || agent_refresh
            || agent_color
            || agent_profile
            || agent_gpu
        {
            Err(deny())
        } else {
            Ok(())
        };
    }
    if metadata
        && (hardware
            || firmware
            || has("hid-identity-compile-check")
            || features
                .iter()
                .any(|f| f.contains("fixture") || f.starts_with("scratch-")))
    {
        return Err(deny());
    }
    if !matches!(role, "service" | "agent")
        || hardware != firmware
        || ((metadata || hardware) && !has("installed-service-candidate"))
    {
        return Err(deny());
    }
    // Each selected Agent contract in fixed order; the write features already
    // require the display query above, and the profile every write.
    let agent = [
        (agent_battery, "agent-battery-report-v1"),
        (agent_display, "session-display-query-partial-v1"),
        (agent_write, "session-display-brightness-write-partial-v1"),
        (agent_hdr, "session-display-hdr-write-partial-v1"),
        (agent_refresh, "session-display-refresh-write-partial-v1"),
        (agent_color, "session-display-color-write-partial-v1"),
        (agent_profile, "session-display-profile-apply-partial-v1"),
        (agent_gpu, "session-gpu-apps-v1"),
    ]
    .into_iter()
    .filter_map(|(selected, marker)| selected.then_some(marker))
    .collect::<Vec<_>>()
    .join(",");
    let expected = if role == "service" {
        if metadata == hardware || !has("startup-custody-v1") || hardware != firmware {
            return Err(deny());
        }
        if metadata {
            "private-service-custody-v1,service-metadata-only-v1"
        } else if temporary {
            "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1"
        } else if battery {
            "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1"
        } else if fan {
            "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2"
        } else if mutation {
            "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1"
        } else if observation {
            "private-service-custody-v1,service-mailbox-observation-v1"
        } else {
            "private-service-custody-v1"
        }
    } else if agent.is_empty() {
        "none"
    } else {
        &agent
    };
    if value != expected {
        return Err(deny());
    }
    Ok(())
}

// Called after SAME custody acquisition and fresh current/frontier admission,
// before launch publication. A matching stale marker never revives a retired epoch.
fn require_submission(epoch: &Epoch, origin: &[u8], submission: &[u8]) -> io::Result<()> {
    if !matches!(epoch.phase.as_str(), "Provisional" | "Committed")
        || submission
            != encode(
                "OpenBlade.NativeStartupSubmission.v1",
                &[
                    &epoch.id,
                    &epoch.request,
                    &digest(origin),
                    &epoch.package,
                    &epoch.service,
                ],
            )
    {
        return Err(deny());
    }
    Ok(())
}

/// The startup reader's policy, for the compiled-identity tests of other
/// modules.
#[cfg(all(
    test,
    any(
        feature = "service-keyboard-driver-mode-read-v1",
        feature = "service-live-readings-v1",
        feature = "service-diagnostics-export-v1",
        feature = "service-lighting-v1"
    )
))]
pub(crate) fn startup_policy_for_tests(identity: &[u8]) -> io::Result<&'static str> {
    startup_policy(identity)
}

/// Whether the compiled identity's service capabilities end with `marker`
/// once the refused markers build.rs appends after it are removed. The
/// order is read from build.rs itself, so a marker added there needs no
/// change in the compiled-identity tests of other modules.
#[cfg(all(
    test,
    any(
        feature = "service-keyboard-driver-mode-read-v1",
        feature = "service-live-readings-v1",
        feature = "service-lighting-v1"
    )
))]
pub(crate) fn ends_with_marker_for_tests(capabilities: &str, marker: &str) -> bool {
    const APPENDS: &str = r#"let capabilities = if role == "service" && has(""#;
    let order: Vec<&str> = include_str!("../build.rs")
        .lines()
        .filter_map(|line| line.trim().strip_prefix(APPENDS)?.split('"').next())
        .collect();
    let Some(at) = order.iter().position(|appended| *appended == marker) else {
        return false;
    };
    let stripped = order[at + 1..]
        .iter()
        .rev()
        .fold(capabilities, |marked, later| {
            marked
                .strip_suffix(later)
                .and_then(|rest| rest.strip_suffix(','))
                .unwrap_or(marked)
        });
    stripped.ends_with(&format!(",{marker}"))
}

/// What the Service of this compiled identity may do at startup. No other
/// role has a startup policy.
fn startup_policy(identity: &[u8]) -> io::Result<&'static str> {
    if identity.starts_with(b"OpenBlade.NativeArtifact.v2\n") {
        let f = lines(identity, "OpenBlade.NativeArtifact.v2", 8)?;
        if f[1] != "service" {
            return Err(deny());
        }
        capabilities(2, f[1], f[4], f[7])?;
        Ok(
            if f[7] == "private-service-custody-v1,service-metadata-only-v1" {
                "service-metadata-only-v1"
            } else if f[7]
                == "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1"
            {
                "service-temporary-charge-v1"
            } else if f[7]
                == "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1"
            {
                "service-battery-policy-v1"
            } else if f[7]
                == "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2"
            {
                "service-fan-mutation-v2"
            } else if f[7]
                == "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1"
            {
                "service-thermal-mutation-v1"
            } else if f[7] == "private-service-custody-v1,service-mailbox-observation-v1" {
                "service-mailbox-observation-v1"
            } else {
                "service-hardware-compile-check"
            },
        )
    } else {
        let f = lines(identity, "OpenBlade.NativeArtifact.v1", 7)?;
        if f[1] != "service" {
            return Err(deny());
        }
        Ok("metadata-only-no-firmware")
    }
}

fn inspect_artifact(
    record: &[u8],
    image: &[u8],
    role: &str,
    release: &Release,
) -> io::Result<String> {
    let schema = if record.starts_with(b"OpenBlade.NativeArtifactRecord.v2\n") {
        2
    } else {
        1
    };
    let f = lines(
        record,
        if schema == 2 {
            "OpenBlade.NativeArtifactRecord.v2"
        } else {
            "OpenBlade.NativeArtifactRecord.v1"
        },
        if schema == 2 { 11 } else { 10 },
    )?;
    capabilities(schema, role, f[4], if schema == 2 { f[10] } else { "none" })?;
    if !artifact_id(f[0], role)
        || f[1] != role
        || f[2] != "x86_64-pc-windows-msvc"
        || f[3] != release.source_revision
        || f[7] != image.len().to_string()
        || f[8] != digest(image)
        || !f[5].starts_with("rustc ")
        || !matches!(f[6], "debug" | "release")
    {
        return Err(deny());
    }
    let features: Vec<_> = f[4].split(',').collect();
    let mut ordered = features.clone();
    ordered.sort_unstable();
    ordered.dedup();
    if features != ordered
        || !features.contains(&match role {
            "service" => "installed-service-candidate",
            GUARDIAN => GUARDIAN_HOST,
            _ => "native-agent-entry-compile-check",
        })
    {
        return Err(deny());
    }
    let u16_at = |n: usize| -> io::Result<u16> {
        Ok(u16::from_le_bytes(
            image.get(n..n + 2).ok_or_else(deny)?.try_into().unwrap(),
        ))
    };
    let u32_at = |n: usize| -> io::Result<u32> {
        Ok(u32::from_le_bytes(
            image.get(n..n + 4).ok_or_else(deny)?.try_into().unwrap(),
        ))
    };
    if image.len() < 512 || image.len() > 64 * 1024 * 1024 || image.get(..2) != Some(b"MZ") {
        return Err(deny());
    }
    let pe = u32_at(60)? as usize;
    if pe > 1024 * 1024
        || image.get(pe..pe + 4) != Some(b"PE\0\0")
        || u16_at(pe + 4)? != 0x8664
        || u16_at(pe + 22)? & 0x2002 != 2
        || u16_at(pe + 20)? != 240
        || u16_at(pe + 24)? != 0x20b
        || u32_at(pe + 24 + 108)? < 16
        || u32_at(pe + 24 + 224)? != 0
        || u32_at(pe + 24 + 228)? != 0
        || u32_at(pe + 24 + 216)? != 0
        || u32_at(pe + 24 + 220)? != 0
    {
        return Err(deny());
    }
    let count = u16_at(pe + 6)? as usize;
    if !(1..=96).contains(&count) {
        return Err(deny());
    }
    let mut marker = None;
    let mut sections = Vec::new();
    for i in 0..count {
        let start = pe + 24 + 240 + 40 * i;
        let name = image.get(start..start + 8).ok_or_else(deny)?;
        let size = u32_at(start + 8)? as usize;
        let rva = u32_at(start + 12)? as usize;
        let raw_size = u32_at(start + 16)? as usize;
        let raw = u32_at(start + 20)? as usize;
        if raw
            .checked_add(raw_size)
            .is_none_or(|end| end > image.len())
        {
            return Err(deny());
        }
        sections.push((rva, size, raw, raw_size));
        if name == b".obid\0\0\0" {
            if marker.is_some() || size == 0 || size > MAX_IDENTITY_BYTES || raw_size < size {
                return Err(deny());
            }
            marker = Some(image.get(raw..raw + size).ok_or_else(deny)?);
        }
    }
    let marker_fields: Vec<_> = f[..7]
        .iter()
        .copied()
        .chain((schema == 2).then_some(f.get(10).copied().unwrap_or("none")))
        .collect();
    if marker
        != Some(
            encode(
                if schema == 2 {
                    "OpenBlade.NativeArtifact.v2"
                } else {
                    "OpenBlade.NativeArtifact.v1"
                },
                &marker_fields,
            )
            .as_slice(),
        )
    {
        return Err(deny());
    }
    let section_bytes = |rva: usize| -> io::Result<&[u8]> {
        let matches: Vec<_> = sections
            .iter()
            .filter(|(base, size, _, _)| rva >= *base && rva - base < *size)
            .collect();
        if matches.len() != 1 {
            return Err(deny());
        }
        let (base, size, raw, raw_size) = *matches[0];
        let offset = rva - base;
        if offset >= raw_size {
            return Err(deny());
        }
        image
            .get(raw + offset..raw + size.min(raw_size))
            .ok_or_else(deny)
    };
    let import_rva = u32_at(pe + 24 + 120)? as usize;
    let import_size = u32_at(pe + 24 + 124)? as usize;
    if !(20..=65536).contains(&import_size) {
        return Err(deny());
    }
    let table = section_bytes(import_rva)?
        .get(..import_size)
        .ok_or_else(deny)?;
    let mut imports = std::collections::BTreeSet::new();
    let mut terminated = false;
    for entry in table.as_chunks::<20>().0 {
        if entry.iter().all(|&b| b == 0) {
            terminated = true;
            break;
        }
        let name_rva = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
        let name = section_bytes(name_rva)?;
        let end = name.iter().position(|&b| b == 0).ok_or_else(deny)?;
        if !(1..=120).contains(&end) || name[..end].iter().any(|b| !(0x21..=0x7e).contains(b)) {
            return Err(deny());
        }
        let name = std::str::from_utf8(&name[..end])
            .map_err(|_| deny())?
            .to_ascii_lowercase();
        if !system_import(&name) {
            return Err(deny());
        }
        imports.insert(name);
    }
    if !terminated
        || imports.into_iter().collect::<Vec<_>>().join(",") != f[9]
        || f[5].len() > 160
        || features
            .iter()
            .any(|s| s.bytes().any(|b| !b.is_ascii_alphanumeric() && b != b'-'))
    {
        return Err(deny());
    }
    Ok(f[0].into())
}

/// The reviewed inbox Windows DLLs a native executable may import by name,
/// besides the `api-ms-win-` API sets. The managed
/// `WindowsNativePackage.IsSystemImport` admits the same names.
const SYSTEM_IMPORTS: &[&str] = &[
    "combase.dll",
    "bcryptprimitives.dll",
    "kernel32.dll",
    "ntdll.dll",
    "advapi32.dll",
    "bcrypt.dll",
    "crypt32.dll",
    "user32.dll",
    "userenv.dll",
    "shell32.dll",
    "ole32.dll",
    "oleaut32.dll",
    "ws2_32.dll",
    "iphlpapi.dll",
    "setupapi.dll",
    "cfgmgr32.dll",
    "powrprof.dll",
    "wtsapi32.dll",
    "secur32.dll",
    "version.dll",
    "wintrust.dll",
    "psapi.dll",
    "gdi32.dll",
    "dwmapi.dll",
    "comctl32.dll",
    "comdlg32.dll",
    "shlwapi.dll",
    "hid.dll",
    "winmm.dll",
    "dbghelp.dll",
    "msvcrt.dll",
    // Inbox Windows Color System: the Agent display query reads the
    // active profile and setColorProfile writes it.
    "mscms.dll",
    // Inbox Windows Web Services XML reader over the Agent battery
    // report's bounded in-memory buffer; no channel or network API.
    "webservices.dll",
];

fn system_import(name: &str) -> bool {
    SYSTEM_IMPORTS.contains(&name)
        || name.starts_with("api-ms-win-")
            && name.ends_with(".dll")
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
}

const PROMOTION_BUDGET: std::time::Duration = std::time::Duration::from_secs(4);
#[derive(Default)]
struct Promotion {
    /// The record of the commit that Setup has not finished publishing.
    pending: Option<Vec<u8>>,
    /// When the attempt stops waiting, for Setup and for holders together.
    until: Option<Instant>,
}
impl Promotion {
    /// Whether the attempt's one wait is over. The first call starts it.
    fn expired(&mut self, now: Instant) -> bool {
        now >= *self.until.get_or_insert(now + PROMOTION_BUDGET)
    }
    /// Somebody holds a record that Setup has just published. What it says is
    /// not known, which proves no change, so the attempt stays the
    /// provisional one it was last verified as, and a provisional epoch admits
    /// no hardware write. All waits of the attempt together end after
    /// `PROMOTION_BUDGET`.
    fn held(&mut self, epoch: &Epoch, now: Instant) -> io::Result<()> {
        if epoch.phase != "Provisional" || self.expired(now) {
            return Err(deny());
        }
        Ok(())
    }
    fn check(
        &mut self,
        epoch: &Epoch,
        selected: &[u8],
        current: &[u8],
        frontier: &[u8],
        phase: Option<&[u8]>,
        now: Instant,
    ) -> io::Result<Option<Epoch>> {
        if selected == current && selected == frontier && self.pending.is_none() {
            return Ok(None);
        }
        let next = Epoch::parse(frontier)?;
        if epoch.phase != "Provisional"
            || next.phase != "Committed"
            || !epoch.same_origin(&next)
            || phase != Some(frontier)
            || !(current == selected || current == frontier)
        {
            return Err(deny());
        }
        let expired = self.expired(now);
        if let Some(expected) = &self.pending
            && (expired || expected != frontier)
        {
            return Err(deny());
        }
        if current == frontier {
            self.pending = None;
            return Ok(Some(next));
        }
        if expired {
            return Err(deny());
        }
        self.pending = Some(frontier.to_vec());
        Ok(None)
    }
}

pub(crate) struct InstalledPackage {
    root: File,
    _ancestors: Vec<File>,
    directories: Vec<File>,
    held: Vec<File>,
    /// The record this package was selected by, and the root's files that
    /// say so.
    selection: Vec<u8>,
    root_selection: Selection,
    mapping: KeptRecord,
    root_path: PathBuf,
    pub(crate) service_path: PathBuf,
    pub(crate) agent_path: PathBuf,
    pub(crate) commitment: [u8; 32],
    denied: bool,
    epoch: Epoch,
    startup_owner: Option<crate::retained_process::RetainedProcessInstance>,
    service_identity: Vec<u8>,
    agent_identity: Vec<u8>,
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    guardian_image: Option<GuardianImage>,
    service_custody: Option<File>,
    service_attempt: Option<ServiceAttempt>,
    /// Files of a test, which cannot have the owner and DACL of a package.
    #[cfg(test)]
    unprotected: bool,
}
/// This process's launch in its generation's attempt history.
struct ServiceAttempt {
    /// The attempts directory, under the retained service custody.
    attempts: File,
    /// The digest of this process's launch record.
    launch: String,
    /// The earlier launches of this generation without a drain record.
    undrained: Undrained,
    /// The last of the earlier launches of this generation.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    latest: Option<sealed_launches::Process>,
    generation: sealed_launches::Generation,
    /// The earlier launches that may be sealed.
    foldable: sealed_launches::Foldable,
}
impl ServiceAttempt {
    /// Seals the earlier launches that drained (`Foldable::seal`), whose
    /// records and stage pass `check`, for `time` at most.
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn seal_drained(
        &mut self,
        time: std::time::Duration,
        check: &dyn Fn(&File) -> io::Result<()>,
    ) -> io::Result<()> {
        self.foldable.seal(
            &self.generation,
            &crate::sealed_files::Folder {
                directory: &self.attempts,
                check,
                until: Instant::now() + time,
                boundary: &|_| Ok(()),
            },
        )
    }
}
impl InstalledPackage {
    // This fixed metadata-only entry contract is committed by the signed service
    // feature identity. Custody lasts until Origin/process teardown, including
    // drain publication after revocation. It is never firmware Authority.
    pub(crate) fn begin_service_attempt(
        &mut self,
        pid: u32,
        created: u64,
        session: u32,
        image: &std::path::Path,
    ) -> io::Result<()> {
        if self.service_custody.is_some()
            || pid == 0
            || created == 0
            || session != 0
            || image != self.service_path
        {
            return Err(deny());
        }
        let origin = retain_bytes(&self.directories[0], "origin.bin", 16384, &mut self.held)?;
        let policy = retain_bytes(
            &self.directories[0],
            "startup-policy.bin",
            2048,
            &mut self.held,
        )?;
        if policy
            != encode(
                "OpenBlade.NativeStartupPolicy.v1",
                &[
                    &self.epoch.id,
                    &digest(&origin),
                    &self.epoch.service,
                    startup_policy(&self.service_identity)?,
                ],
            )
        {
            return Err(deny());
        }
        let attempts = paths::open_directory(&self.directories[0], OsStr::new("attempts"))?;
        paths::verify_security(&attempts, Policy::Directory { extra_rights: 0 })?;
        let custody = paths::open_relative(
            &attempts,
            OsStr::new("custody.lock"),
            windows_sys::Win32::Storage::FileSystem::FILE_GENERIC_READ,
            0,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )?;
        paths::check_regular_file(&custody)?;
        paths::verify_security(&custody, Policy::PrivateCustody)?;
        if read_bytes(&custody, 256)?
            != encode("OpenBlade.NativeServiceCustody.v1", &[&self.epoch.id])
        {
            return Err(deny());
        }
        self.service_custody = Some(custody);
        // Pending starts must revalidate after acquiring custody, so Setup can
        // retire while holding the same lock without an old startup entering.
        self.require_current()?;
        let submission =
            retain_bytes(&self.directories[0], "submission.bin", 2048, &mut self.held)?;
        require_submission(&self.epoch, &origin, &submission)?;
        let generation = sealed_launches::Generation::new(
            &self.epoch,
            &origin,
            image,
            matches!(
                startup_policy(&self.service_identity)?,
                "service-mailbox-observation-v1"
                    | "service-thermal-mutation-v1"
                    | "service-fan-mutation-v2"
                    | "service-battery-policy-v1"
                    | "service-temporary-charge-v1"
            ),
        )?;
        // The retained directory ancestry prevents path replacement during this
        // bounded enumeration; individual records are opened relative to it.
        let attempt_path = self
            .service_path
            .parent()
            .and_then(std::path::Path::parent)
            .ok_or_else(deny)?
            .join("attempts");
        let names = std::fs::read_dir(attempt_path)?
            .take(MAXIMUM_ATTEMPT_ENTRIES + 1)
            .map(|entry| {
                entry.and_then(|entry| entry.file_name().into_string().map_err(|_| deny()))
            })
            .collect::<io::Result<Vec<_>>>()?;
        let process = (pid, created);
        let history = require_launch_budget(
            names,
            |name| {
                let record = paths::open_relative(
                    &attempts,
                    OsStr::new(name),
                    FILE_GENERIC_READ,
                    FILE_SHARE_READ,
                    FILE_OPEN,
                    FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
                )?;
                paths::check_regular_file(&record)?;
                paths::verify_security(&record, Policy::Record)?;
                read_bytes(&record, 16384)
            },
            &generation,
            process,
        )?;
        let bytes = generation.launch(process);
        create_attempt_record(
            &attempts,
            &sealed_launches::launch_name(process),
            &bytes,
            record_end(),
        )?;
        self.service_attempt = Some(ServiceAttempt {
            attempts,
            launch: digest(&bytes),
            undrained: history.undrained,
            #[cfg(all(
                feature = "service-hyperboost-v1",
                feature = "service-profile-triggers-v1"
            ))]
            latest: history.latest,
            generation,
            foldable: history.foldable,
        });
        Ok(())
    }
    /// The earlier processes of this generation that left no drain record,
    /// as this process's attempt found the history under the custody it
    /// still holds. Without an attempt nothing is known.
    pub(crate) fn undrained_launches(&self) -> io::Result<Undrained> {
        if self.service_custody.is_none() {
            return Err(deny());
        }
        self.service_attempt
            .as_ref()
            .map(|attempt| attempt.undrained.clone())
            .ok_or_else(deny)
    }
    /// The process of this generation's last launch before this one, as an
    /// owner record names it, by creation time. `None` when there is none or
    /// it is no older than this process, so that the clock went back.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(crate) fn latest_launch(&self) -> io::Result<Option<String>> {
        let attempt = self.service_attempt.as_ref().ok_or_else(deny)?;
        Ok(attempt
            .latest
            .map(|(pid, created)| format!("{pid}:{created}")))
    }
    /// Seals the drained launches of earlier processes, under the custody this
    /// process still holds. `Origin::seal_drained_launches` takes the proof of a
    /// clean end that this needs.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(crate) fn seal_drained_launches(&mut self) -> io::Result<()> {
        if self.service_custody.is_none() {
            return Err(deny());
        }
        self.service_attempt
            .as_mut()
            .ok_or_else(deny)?
            .seal_drained(crate::sealed_files::FOLD_TIME, &|file| {
                paths::verify_security(file, Policy::Record)
            })
    }
    pub(crate) fn record_metadata_drain(
        &self,
        pid: u32,
        created: u64,
        until: Instant,
    ) -> io::Result<()> {
        if matches!(
            startup_policy(&self.service_identity)?,
            "service-mailbox-observation-v1"
                | "service-thermal-mutation-v1"
                | "service-fan-mutation-v2"
                | "service-battery-policy-v1"
                | "service-temporary-charge-v1"
        ) {
            return Err(deny());
        }
        let ServiceAttempt {
            attempts, launch, ..
        } = self.service_attempt.as_ref().ok_or_else(deny)?;
        if self.service_custody.is_none() {
            return Err(deny());
        }
        publish_metadata_drain(&self.epoch.id, launch, pid, created, |name, bytes| {
            create_attempt_record(attempts, name, bytes, until)
        })
    }
    pub(crate) fn record_transport_drain(
        &self,
        pid: u32,
        created: u64,
        until: Instant,
    ) -> io::Result<()> {
        let ServiceAttempt {
            attempts, launch, ..
        } = self.service_attempt.as_ref().ok_or_else(deny)?;
        if self.service_custody.is_none()
            || !matches!(
                startup_policy(&self.service_identity)?,
                "service-mailbox-observation-v1"
                    | "service-thermal-mutation-v1"
                    | "service-fan-mutation-v2"
                    | "service-battery-policy-v1"
                    | "service-temporary-charge-v1"
            )
        {
            return Err(deny());
        }
        create_attempt_record(
            attempts,
            &format!("drain-{pid}-{created}.bin"),
            &encode(
                "OpenBlade.NativeTransportDrain.v1",
                &[
                    &self.epoch.id,
                    launch,
                    &pid.to_string(),
                    &created.to_string(),
                ],
            ),
            until,
        )
    }
    pub(crate) fn mailbox_mapping(&self) -> io::Result<Vec<u8>> {
        if !matches!(
            startup_policy(&self.service_identity)?,
            "service-mailbox-observation-v1"
                | "service-thermal-mutation-v1"
                | "service-fan-mutation-v2"
                | "service-battery-policy-v1"
                | "service-temporary-charge-v1"
        ) {
            return Err(deny());
        }
        let expected_prefix = [
            &self.epoch.id,
            &self.epoch.installation,
            &self.epoch.request,
            &self.epoch.package,
        ];
        let bytes = self
            .mapping
            .read(&self.directories[0], 4096, verify_record)?;
        let f = lines(&bytes, "OpenBlade.ManagedMailboxEpoch.v2", 8)?;
        if f[2..6] != expected_prefix || !is_hex(f[6], 32) || !is_hex(f[7], 64) {
            return Err(deny());
        }
        Ok(bytes)
    }
    pub(crate) fn identity(&self, role: &str) -> &[u8] {
        if role == "service" {
            &self.service_identity
        } else {
            &self.agent_identity
        }
    }
    /// The Fan Stop guardian image this package carries, held open like the
    /// other role images, or `None` for a package without one.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    pub(crate) fn guardian_image(&self) -> Option<GuardianImage> {
        self.guardian_image.clone()
    }
    pub(crate) fn epoch_id(&self) -> &str {
        &self.epoch.id
    }
    pub(crate) fn installation(&self) -> &str {
        &self.epoch.installation
    }
    pub(crate) fn is_committed(&self) -> bool {
        self.epoch.phase == "Committed"
    }

    /// Requires the owner and DACL of everything held open.
    fn require_protection(&self) -> io::Result<()> {
        #[cfg(test)]
        if self.unprotected {
            return Ok(());
        }
        for (i, d) in self._ancestors.iter().enumerate() {
            paths::verify_security(
                d,
                if i + 1 == self._ancestors.len() {
                    Policy::PROGRAM_DATA
                } else {
                    Policy::ANCESTOR
                },
            )?;
        }
        paths::verify_descriptor(&self.root, paths::accepts_public_native_root)?;
        for d in &self.directories {
            paths::verify_security(d, Policy::Directory { extra_rights: 0 })?;
        }
        for file in &self.held {
            paths::check_regular_file(file)?;
            paths::verify_security(file, Policy::Record)?;
        }
        Ok(())
    }
    fn record_check(&self) -> fn(&File) -> io::Result<()> {
        #[cfg(test)]
        if self.unprotected {
            return |_| Ok(());
        }
        verify_record
    }

    pub(crate) fn require_current(&mut self) -> io::Result<()> {
        self.require_current_at(Instant::now())
    }
    fn require_current_at(&mut self, now: Instant) -> io::Result<()> {
        if self.denied {
            return Err(deny());
        }
        let result = (|| {
            self.require_protection()?;
            require_no_retirement(&self.directories[0])?;
            // Setup commits phase -> frontier -> current. Treat only this exact
            // authenticated live-attempt interval as typed pending promotion.
            // Unrelated/unknown publication remains terminal; no startup is replayed.
            let store = Store {
                root: &self.root,
                path: &self.root_path,
                check: self.record_check(),
            };
            let verified = self.root_selection.verify(
                &store,
                &self.directories[0],
                &mut self.epoch,
                &mut self.selection,
                now,
            )?;
            if verified == Verified::Committed {
                self.commitment = Sha256::digest(&self.selection).into();
                self.startup_owner = None;
            }
            app_names(
                self.service_path.parent().ok_or_else(deny)?,
                self.epoch.recipe(),
            )?;
            // Setup ends right after its commit. While somebody holds a record,
            // this process cannot see whether there is one, so Setup's end says
            // nothing yet. The next verification that reads the records follows
            // the commit or finds Setup gone.
            if verified != Verified::Held
                && let Some(owner) = &mut self.startup_owner
            {
                owner
                    .check_live()
                    .map_err(crate::retained_process::instance_io)?;
            }
            Ok(())
        })();
        if result.is_err() {
            self.denied = true;
        }
        result
    }
}
fn require_no_retirement(parent: &File) -> io::Result<()> {
    match open_file(parent, "Retired.bin", false) {
        Err(error) if paths::missing_leaf(&error) => Ok(()),
        _ => Err(deny()),
    }
}
fn verify_record(file: &File) -> io::Result<()> {
    paths::verify_security(file, Policy::Record)
}
fn open_file(parent: &File, name: &str, mutable: bool) -> io::Result<File> {
    open_record(parent, name, mutable, verify_record)
}
/// Opens the record `name`, whose protection `check` accepts. Only a
/// `mutable` one may be replaced while it is held.
fn open_record(
    parent: &File,
    name: &str,
    mutable: bool,
    check: fn(&File) -> io::Result<()>,
) -> io::Result<File> {
    let file = paths::open_relative(
        parent,
        OsStr::new(name),
        FILE_GENERIC_READ,
        FILE_SHARE_READ | if mutable { FILE_SHARE_DELETE } else { 0 },
        FILE_OPEN,
        FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
    )?;
    paths::check_regular_file(&file)?;
    check(&file)?;
    Ok(file)
}
/// A record that is read again and again. It stays open from its first read,
/// so nobody can refuse a later one, and the file keeps its name and bytes.
struct KeptRecord {
    name: &'static str,
    file: std::cell::OnceCell<File>,
}
impl KeptRecord {
    const fn new(name: &'static str) -> Self {
        Self {
            name,
            file: std::cell::OnceCell::new(),
        }
    }
    /// Requires the protection `check` accepts, once the record is kept.
    fn verify(&self, check: fn(&File) -> io::Result<()>) -> io::Result<()> {
        self.file.get().map_or(Ok(()), |kept| {
            paths::check_regular_file(kept)?;
            check(kept)
        })
    }
    /// The bytes of `folder`'s record.
    fn read(
        &self,
        folder: &File,
        max: u64,
        check: fn(&File) -> io::Result<()>,
    ) -> io::Result<Vec<u8>> {
        let file = match self.file.get() {
            Some(kept) => {
                self.verify(check)?;
                kept
            }
            None => {
                let opened = open_record(folder, self.name, false, check)?;
                self.file.get_or_init(|| opened)
            }
        };
        read_bytes(file, max)
    }
}
/// The bytes of a record that is held open, whatever somebody has locked.
fn read_bytes(file: &File, max: u64) -> io::Result<Vec<u8>> {
    let size = file.metadata()?.len();
    if size == 0 || size > max {
        return Err(deny());
    }
    let mut bytes = Vec::with_capacity(size as usize);
    paths::Unlocked::new(file)
        .take(size + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 != size || file.metadata()?.len() != size {
        return Err(deny());
    }
    Ok(bytes)
}
fn retain_bytes(parent: &File, name: &str, max: u64, held: &mut Vec<File>) -> io::Result<Vec<u8>> {
    let file = open_file(parent, name, false)?;
    let bytes = read_bytes(&file, max)?;
    held.push(file);
    Ok(bytes)
}
fn app_names(app_path: &std::path::Path, recipe: &Recipe) -> io::Result<()> {
    let mut names = std::fs::read_dir(app_path)?
        .map(|e| e.map(|e| e.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    names.sort();
    let mut expected: Vec<_> = recipe.images.iter().map(|image| image.file).collect();
    expected.sort_unstable();
    if names != expected {
        return Err(deny());
    }
    Ok(())
}
/// Requires that `original`, a handle the custody keeps, is the signed
/// installer of `release`.
fn require_installer(original: &File, release: &Release) -> io::Result<()> {
    if original.metadata()?.len() != release.installer_size {
        return Err(deny());
    }
    let mut hash = Sha256::new();
    // One byte more than the size shows a file that is longer.
    let read = io::copy(
        &mut io::BufReader::with_capacity(
            81920,
            paths::Unlocked::new(original).take(release.installer_size.saturating_add(1)),
        ),
        &mut hash,
    )?;
    if read != release.installer_size || hex(&hash.finalize()) != release.installer_sha256 {
        return Err(deny());
    }
    Ok(())
}

fn pin(path: &std::path::Path) -> io::Result<(File, Vec<File>)> {
    let (root, ancestors, _) = paths::pin_root(path)?;
    paths::require_ntfs(&root)?;
    for (i, d) in ancestors.iter().enumerate() {
        paths::verify_security(
            d,
            if i + 1 == ancestors.len() {
                Policy::PROGRAM_DATA
            } else {
                Policy::ANCESTOR
            },
        )?;
    }
    paths::verify_descriptor(&root, paths::accepts_public_native_root)?;
    Ok((root, ancestors))
}

pub(crate) fn read_installed_package() -> io::Result<InstalledPackage> {
    read_package(false)
}
pub(crate) fn read_startup_package() -> io::Result<InstalledPackage> {
    read_package(true)
}
fn read_package(allow_provisional: bool) -> io::Result<InstalledPackage> {
    let data = crate::service_install_identity::known_folder(&FOLDERID_ProgramData)?;
    let root_path = data.join("OpenBlade.NativeEpochs");
    let (root, ancestors) = pin(&root_path)?;
    let root_record = open_file(&root, "root.bin", false)?;
    if read_bytes(&root_record, 256)? != b"OpenBlade.NativeRoot.v1\nlegacy-store-absent\n" {
        return Err(deny());
    }
    let (root_selection, selection) = Selection::open(&Store {
        root: &root,
        path: &root_path,
        check: verify_record,
    })?;
    let epoch = Epoch::parse(&selection)?;
    // Provisional proof is held only by the live Setup transaction; it is never
    // reconstructed from disk, a PID, a lock collision or reboot state.
    if epoch.phase != "Committed" && !(allow_provisional && epoch.phase == "Provisional") {
        return Err(deny());
    }
    let generation = paths::open_directory(&root, OsStr::new(&epoch.id))?;
    paths::verify_security(&generation, Policy::Directory { extra_rights: 0 })?;
    require_no_retirement(&generation)?;
    let mut held = Vec::new();
    let phase = retain_bytes(
        &generation,
        &format!("{}.bin", epoch.phase),
        16384,
        &mut held,
    )?;
    if phase != selection {
        return Err(deny());
    }
    let origin = Epoch::parse(&retain_bytes(&generation, "origin.bin", 16384, &mut held)?)?;
    if origin.phase != "Provisional" || !epoch.same_origin(&origin) {
        return Err(deny());
    }
    let startup_owner = if epoch.phase == "Provisional" {
        let bytes = retain_bytes(&generation, "startup-owner.bin", 16384, &mut held)?;
        if digest(&bytes) != epoch.owner {
            return Err(deny());
        }
        let owner = StartupOwner::parse(&bytes)?;
        if owner.epoch != epoch.id || owner.request != epoch.request {
            return Err(deny());
        }
        Some(
            crate::retained_process::RetainedProcessInstance::capture_expected(
                owner.pid,
                owner.created,
                &owner.image,
                owner.session,
            )?,
        )
    } else {
        None
    };
    let package = retain_bytes(&generation, "package.bin", 16384, &mut held)?;
    let package = committed_package(&package, &epoch)?;
    let (f, recipe) = (&package.fields, package.recipe);
    let manifest = retain_bytes(&generation, "release.json", 4096, &mut held)?;
    let signature = retain_bytes(&generation, "release.sig", 64, &mut held)?;
    let projection = retain_bytes(&generation, "verification.bin", 2048, &mut held)?;
    let release = authenticate_bound_projection(&projection, f[11], &manifest, &signature)?;
    require_release_binding(f, &epoch.installation, &release, &manifest, &signature)?;
    let inventory = retain_bytes(&generation, "roles.bin", 4096, &mut held)?;
    if digest(&inventory) != f[7] {
        return Err(deny());
    }
    let digests = role_digests(&inventory, recipe, &release)?;
    let original = open_file(&generation, "package.exe", false)?;
    require_installer(&original, &release)?;
    held.push(original);
    let app = paths::open_directory(&generation, OsStr::new("app"))?;
    paths::verify_security(&app, Policy::Directory { extra_rights: 0 })?;
    // Full app-local closure is deliberately bounded by the authenticated recipe.
    // Protected projection custody is part of the privileged installer TCB. The
    // original signed package remains independently verifiable, not a live HMAC.
    let app_path = root_path.join(&epoch.id).join("app");
    app_names(&app_path, recipe)?;
    let mut image_files = Vec::with_capacity(recipe.images.len());
    let images = recipe
        .images
        .iter()
        .map(|image| retain_bytes(&app, image.file, 64 * 1024 * 1024, &mut image_files))
        .collect::<io::Result<Vec<_>>>()?;
    require_role_images(&package, &images, &digests, &epoch, &release)?;
    // Every recipe lists the Service and the Session Agent first.
    let (service, agent) = (&images[0], &images[1]);
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    let guardian_image = guardian_image::held(recipe, &app_path, &digests, &image_files)?;
    held.append(&mut image_files);
    held.push(root_record);
    let mut result = InstalledPackage {
        root,
        _ancestors: ancestors,
        directories: vec![generation, app],
        held,
        commitment: Sha256::digest(&selection).into(),
        selection,
        root_selection,
        mapping: KeptRecord::new("managed-handoff.bin"),
        root_path,
        service_path: app_path.join("OpenBlade.Service.exe"),
        agent_path: app_path.join("OpenBlade.SessionAgent.exe"),
        denied: false,
        service_identity: compiled_record(service)?.to_vec(),
        agent_identity: compiled_record(agent)?.to_vec(),
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        guardian_image,
        epoch,
        startup_owner,
        service_custody: None,
        service_attempt: None,
        #[cfg(test)]
        unprotected: false,
    };
    result.require_current()?;
    Ok(result)
}

#[cfg(test)]
#[path = "native_package/role_feature_tests.rs"]
mod role_feature_tests;
#[cfg(test)]
#[path = "native_package/tests.rs"]
pub(crate) mod tests;

/// Original generation proof for the new battery/coexistence family. It does
/// not consult current selection or launch a retired image. All authenticated
/// inputs remain pinned against replacement for the lifetime of the owner Store.
#[cfg(feature = "service-thermal-mutation-v1")]
pub(crate) struct HistoricalBatteryProducer {
    installation: String,
    epoch: String,
    artifact: String,
    temporary: bool,
    _held: Vec<File>,
}
#[cfg(feature = "service-thermal-mutation-v1")]
impl HistoricalBatteryProducer {
    pub(crate) fn verify_temporary(&self) -> io::Result<()> {
        if self.temporary { Ok(()) } else { Err(deny()) }
    }
    pub(crate) fn verify(&self, installation: &str, epoch: &str, artifact: &str) -> io::Result<()> {
        if installation != self.installation || epoch != self.epoch || artifact != self.artifact {
            return Err(deny());
        }
        Ok(())
    }
}
#[cfg(feature = "service-thermal-mutation-v1")]
pub(crate) fn historical_battery_producer(
    root_path: &std::path::Path,
    installation: &str,
    epoch: &str,
    artifact: &str,
) -> io::Result<HistoricalBatteryProducer> {
    // The service supplies these fields from its immutable authenticated Active
    // record. Keep this shared package verifier independent of service ownership
    // types; the agent gains no owner-store or mutation authority.
    if !is_hex(installation, 32) || !is_hex(epoch, 32) || !artifact_id(artifact, "service") {
        return Err(deny());
    }
    let (root, mut ancestors) = pin(root_path)?;
    let mut held = Vec::new();
    if retain_bytes(&root, "root.bin", 256, &mut held)?
        != b"OpenBlade.NativeRoot.v1\nlegacy-store-absent\n"
    {
        return Err(deny());
    }
    let generation = paths::open_directory(&root, OsStr::new(epoch))?;
    paths::verify_security(&generation, Policy::Directory { extra_rights: 0 })?;
    let origin = Epoch::parse(&retain_bytes(&generation, "origin.bin", 16384, &mut held)?)?;
    if origin.phase != "Provisional"
        || origin.id != epoch
        || origin.installation != installation
        || origin.service != artifact
    {
        return Err(deny());
    }
    let package = retain_bytes(&generation, "package.bin", 16384, &mut held)?;
    let PackageRecord {
        fields: f,
        artifacts,
        ..
    } = committed_package(&package, &origin)?;
    let manifest = retain_bytes(&generation, "release.json", 4096, &mut held)?;
    let signature = retain_bytes(&generation, "release.sig", 64, &mut held)?;
    let projection = retain_bytes(&generation, "verification.bin", 2048, &mut held)?;
    let release = authenticate_bound_projection(&projection, f[11], &manifest, &signature)?;
    require_release_binding(&f, &origin.installation, &release, &manifest, &signature)?;
    let original = open_file(&generation, "package.exe", false)?;
    require_installer(&original, &release)?;
    held.push(original);
    let app = paths::open_directory(&generation, OsStr::new("app"))?;
    paths::verify_security(&app, Policy::Directory { extra_rights: 0 })?;
    let service = retain_bytes(&app, "OpenBlade.Service.exe", 64 * 1024 * 1024, &mut held)?;
    let policy = startup_policy(compiled_record(&service)?)?;
    if inspect_artifact(&artifacts[0], &service, "service", &release)? != artifact
        || !matches!(
            policy,
            "service-battery-policy-v1" | "service-temporary-charge-v1"
        )
    {
        return Err(deny());
    }
    held.push(app);
    held.push(generation);
    held.push(root);
    held.append(&mut ancestors);
    Ok(HistoricalBatteryProducer {
        installation: installation.to_owned(),
        epoch: epoch.to_owned(),
        artifact: artifact.to_owned(),
        temporary: policy == "service-temporary-charge-v1",
        _held: held,
    })
}
