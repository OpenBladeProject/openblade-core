//! The two trust domains a native package can belong to. The list is closed,
//! and nothing signed or recorded for one is accepted for the other. The
//! managed side states the same values in NativeReleaseTrust.cs, and
//! native-release-trust-v1.json holds both to them.

use super::{ZERO, decode64, digest, encode, is_hex};
use crate::windows_protected_path as paths;
use std::io;

/// Release signing keys: the key and a spare, each as base64 of its P-256
/// SPKI. The list is empty, so every Release package is refused. It may only
/// grow: records signed by a removed key can never be read again. The managed
/// list also marks the keys that are for records only. This one does not,
/// because these readers open only what Setup already admitted.
pub(super) const RELEASE_KEYS: &[&str] = &[];
/// The installation every release shares. No LocalDev enrollment, package or
/// record may carry it.
pub(super) const RELEASE_INSTALLATION: &str = "b37bac8d-9b31-4d07-9fcb-728581340628";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum TrustDomain {
    LocalDev,
    Release,
}
impl TrustDomain {
    /// The domain a manifest's channel or a record's first field names.
    pub(super) fn named(name: &str) -> Option<Self> {
        [Self::LocalDev, Self::Release]
            .into_iter()
            .find(|domain| domain.name() == name)
    }
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::LocalDev => "LocalDev",
            Self::Release => "Release",
        }
    }
    /// Hashed before the manifest, so a signature made for one domain never
    /// verifies in the other, whichever key made it.
    pub(super) fn signed_prefix(self) -> &'static [u8] {
        match self {
            Self::LocalDev => b"OpenBlade-Local-Dev-Deployment-Manifest-v1\0",
            Self::Release => b"OpenBlade-Release-Deployment-Manifest-v1\0",
        }
    }
    /// Whether a package of this domain may name `installation`: the product's
    /// own for a release, and any other canonical ID for LocalDev.
    pub(super) fn admits_installation(self, installation: &str) -> bool {
        let product = installation == RELEASE_INSTALLATION;
        match self {
            Self::Release => product,
            Self::LocalDev => {
                let groups: Vec<_> = installation.split('-').collect();
                !product
                    && groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12])
                    && groups.iter().all(|group| is_hex(group, group.len()))
                    && installation.bytes().any(|b| !matches!(b, b'0' | b'-'))
            }
        }
    }
    /// The four version words of a build of this domain, as roles.bin lists
    /// them. A release `X.Y.Z` is `X.Y.Z.0` and `X.Y.Z-nightly.N` is
    /// `X.Y.Z.N`, as build/BuildIdentity.ps1 numbers them. Major versions
    /// 65534 and 65535 belong to LocalDev builds.
    pub(super) fn version_words(self, version: &str) -> Option<[u16; 4]> {
        let (base, nightly) = match (self, version.split_once("-nightly.")) {
            (Self::Release, Some((base, build))) => (base, Some(word(build).filter(|&n| n > 0)?)),
            _ => (version, None),
        };
        let mut words = base.split('.').map(word).collect::<Option<Vec<_>>>()?;
        // A release has three words of its own; the build number is the fourth.
        words.extend(nightly.or((self == Self::Release).then_some(0)));
        let words: [u16; 4] = words.try_into().ok()?;
        match self {
            Self::Release => words[0] < 65534,
            Self::LocalDev => words[0] == 65535 && words[1..].iter().all(|&part| part < 65535),
        }
        .then_some(words)
    }
}
/// A canonical decimal version word.
fn word(text: &str) -> Option<u16> {
    text.parse::<u16>()
        .ok()
        .filter(|value| value.to_string() == text)
}

/// Each of `keys` with its ID. One that is malformed or listed twice makes the
/// whole list untrusted, as in the managed reader.
pub(super) fn trusted_keys<'a>(keys: &[&'a str]) -> Option<Vec<(String, &'a str)>> {
    let mut trusted: Vec<(String, &str)> = Vec::new();
    for spki in keys {
        let key = digest(&decode64(spki).ok()?);
        if trusted.iter().any(|(id, _)| *id == key) {
            return None;
        }
        trusted.push((key, spki));
    }
    Some(trusted)
}

/// The one verification projection of a built-in key. No enrollment took
/// part, so the enrollment digest is zero.
pub(super) fn release_projection(key: &str, spki: &str) -> Vec<u8> {
    encode(
        "OpenBlade.NativeVerification.v1",
        &[
            TrustDomain::Release.name(),
            RELEASE_INSTALLATION,
            "built-in-release-keys",
            key,
            spki,
            ZERO,
        ],
    )
}

/// What refused a release. The shared vectors name it for each input.
#[derive(Clone, Copy, Debug)]
pub(super) enum Refusal {
    /// The verification record, or its key or installation.
    Record,
    Manifest,
    /// The manifest is of the other domain than the record.
    OtherDomain,
    Installation,
    Key,
    Signature,
}
impl From<Refusal> for io::Error {
    fn from(refusal: Refusal) -> Self {
        paths::denied(match refusal {
            Refusal::Record => "the native verification record is changed or not trusted",
            Refusal::Manifest => "the native release manifest is not admitted",
            Refusal::OtherDomain => {
                "LocalDev and Release packages are separate trust domains; one computer never mixes them"
            }
            Refusal::Installation => "the native release belongs to another installation",
            Refusal::Key => "the native release was signed by another key than its record names",
            Refusal::Signature => "the native release signature is invalid",
        })
    }
}

#[cfg(test)]
#[path = "trust_domain_tests.rs"]
mod tests;
