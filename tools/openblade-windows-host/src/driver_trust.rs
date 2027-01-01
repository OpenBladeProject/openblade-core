//! Installed Windows driver API trust: managed `WindowsRazerDriverApiDiscovery`
//! and `WindowsDriverApiTrust` (`src/OpenBlade.Platform`).
//!
//! `package::capture` binds an exact device endpoint to its installed driver
//! package: the kernel service and its System32\drivers image, the endpoint's
//! published INF and its DriverStore copy, the INF's x64 model, service and
//! catalog declarations, the active image against the stored one, and
//! WinVerifyTrust of the catalog and its members under the Microsoft Windows
//! Hardware Compatibility Publisher. Nothing is allowlisted by build or hash:
//! a compatible update that keeps the binding and the trust is admitted.
//!
//! The pure parts (path resolution, the INF contract, the member-algorithm
//! policy and the trust cache) are tested here; the Windows calls are in
//! `windows` and are reached only through the `Machine` boundary.
//!
//! The Service's NVML loader (`nvml_library`) holds the display driver
//! package's `nvml.dll` through `windows::hold_signed_file`, matches its
//! signer to NVIDIA's publisher identity (`matches_publisher_identity`) and
//! checks the held handle's membership in the package catalog with
//! `windows::verify_held_catalog_member`.

#[cfg(feature = "agent-thx-audio-v1")]
#[allow(dead_code)] // Only the installed Agent's THX base-audio diagnostic calls it.
pub(crate) mod inbox_member;
pub(crate) mod inf;
pub(crate) mod package;
pub(crate) mod paths;
#[cfg(not(test))]
pub(crate) mod windows;

#[cfg(test)]
mod tests;

/// Managed `WindowsDriverApiTrust.MicrosoftHardwareCompatibilityPublisher`.
pub(crate) const MICROSOFT_HARDWARE_COMPATIBILITY_PUBLISHER: &str = "CN=Microsoft Windows Hardware Compatibility Publisher, O=Microsoft Corporation, L=Redmond, S=Washington, C=US";

/// Managed `TRUST_E_NOSIGNATURE`.
pub(crate) const TRUST_E_NOSIGNATURE: i32 = 0x800B_0100_u32 as i32;

/// Managed `WindowsDriverApiTrust.MaximumEmbeddedSignatures`.
const MAXIMUM_EMBEDDED_SIGNATURES: u32 = 4;

/// A validator's own rejection: its managed reason code and message
/// (`WindowsRazerDriverApiDiscovery.Reject`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Reject {
    pub(crate) reason: &'static str,
    pub(crate) message: String,
}

pub(crate) fn reject(reason: &'static str, message: impl Into<String>) -> Reject {
    Reject {
        reason,
        message: message.into(),
    }
}

/// Managed `Exception.Message` of an error: a Windows error's system text
/// alone, as `Win32Exception.Message` carries it, without the
/// " (os error N)" Rust appends.
pub(crate) fn error_message(error: &std::io::Error) -> String {
    let text = error.to_string();
    match error.raw_os_error() {
        Some(code) => text
            .strip_suffix(&format!(" (os error {code})"))
            .map_or_else(|| text.clone(), str::to_owned),
        None => text,
    }
}

impl From<std::io::Error> for Reject {
    fn from(error: std::io::Error) -> Self {
        reject("PackageInspectionFailed", error_message(&error))
    }
}

/// Managed `VerifyCatalogMemberAlgorithms`: the member is looked up by its
/// SHA256 hash, and by SHA1 only when Windows reports the SHA256 lookup as
/// unsigned. The content identity stays SHA256 either way.
pub(crate) fn verify_member_algorithms(
    mut verify: impl FnMut(&str) -> std::io::Result<i32>,
) -> std::io::Result<()> {
    let mut status = verify("SHA256")?;
    if status == 0 {
        return Ok(());
    }
    if status == TRUST_E_NOSIGNATURE {
        status = verify("SHA1")?;
        if status == 0 {
            return Ok(());
        }
    }
    Err(std::io::Error::other(format!(
        "Windows rejected driver catalog member trust (0x{:08X}).",
        status as u32
    )))
}

/// Managed `ValidatePublishers`: one to 16 unique, non-empty, trimmed full
/// subjects of at most 512 characters.
pub(crate) fn validate_publishers<'a>(publishers: &[&'a str]) -> std::io::Result<Vec<&'a str>> {
    if publishers.is_empty() || publishers.len() > 16 {
        return Err(std::io::Error::other(
            "At least one bounded publisher subject is required.",
        ));
    }
    let mut unique = Vec::with_capacity(publishers.len());
    for publisher in publishers {
        if publisher.is_empty()
            || publisher.encode_utf16().count() > 512
            || *publisher != publisher.trim()
            || unique.contains(publisher)
        {
            return Err(std::io::Error::other(
                "Publisher subjects must be non-empty, bounded, unique full subjects.",
            ));
        }
        unique.push(*publisher);
    }
    Ok(unique)
}

/// Managed `MatchesExpectedPublisher`: an exact, ordinal subject match.
pub(crate) fn matches_publisher(subject: &str, expected: &[&str]) -> bool {
    expected.contains(&subject)
}

/// Managed `RequireSignatureFrom`: one of a file's first four embedded
/// signatures is trusted and its verified signer is one of `publishers`.
/// `query` gives the signature's WinVerifyTrust status by index, zero being
/// the primary one, and on success the subject of the signer in that
/// verification's provider state. Each signature covers the whole file, so one
/// match suffices; an untrusted or unrelated signature neither satisfies nor
/// hides it.
#[cfg_attr(not(feature = "service-live-readings-v1"), allow(dead_code))]
pub(crate) fn require_signature_from(
    publishers: &[&str],
    mut query: impl FnMut(u32) -> std::io::Result<(i32, Option<String>)>,
) -> std::io::Result<()> {
    let mut statuses = Vec::new();
    for index in 0..MAXIMUM_EMBEDDED_SIGNATURES {
        let (status, publisher) = query(index)?;
        if status == 0 && publisher.is_some_and(|subject| matches_publisher(&subject, publishers)) {
            return Ok(());
        }
        statuses.push(format!("0x{:08X}", status as u32));
    }
    Err(std::io::Error::other(format!(
        "Windows found no trusted embedded driver signature from the required publisher ({}).",
        statuses.join(", ")
    )))
}

/// A publisher identity match for a vendor whose code-signing subject
/// carries an organizational unit: every other attribute of the verified
/// subject, in order, must equal `expected`'s exactly, and `OU` attributes
/// are ignored. An organizational unit is not part of the organization
/// identity a CA validates and can change when a certificate is renewed, so
/// ignoring it keeps a compatible driver update signed under a renewed
/// certificate admitted. A subject that does not split into attributes, a
/// multi-valued name or an unbalanced quote matches nothing.
#[cfg_attr(
    not(any(
        feature = "service-live-readings-v1",
        feature = "service-gpu-clock-tuning-v1"
    )),
    allow(dead_code)
)]
pub(crate) fn matches_publisher_identity(subject: &str, expected: &str) -> bool {
    match (identity_attributes(subject), identity_attributes(expected)) {
        (Some(subject), Some(expected)) => !expected.is_empty() && subject == expected,
        _ => false,
    }
}

/// The trimmed attributes of an X.500 name string as `CertNameToStrW`
/// writes it (`windows::verified_publisher`), other than `OU`, split at the
/// commas outside quotes. None when an attribute has no type, is
/// multi-valued (`+` outside quotes) or a quote is unbalanced.
#[cfg_attr(
    not(any(
        feature = "service-live-readings-v1",
        feature = "service-gpu-clock-tuning-v1"
    )),
    allow(dead_code)
)]
fn identity_attributes(subject: &str) -> Option<Vec<&str>> {
    let mut pieces = Vec::new();
    let (mut start, mut quoted) = (0, false);
    for (index, character) in subject.char_indices() {
        match character {
            '"' => quoted = !quoted,
            '+' if !quoted => return None,
            ',' if !quoted => {
                pieces.push(&subject[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    if quoted {
        return None;
    }
    pieces.push(&subject[start..]);
    let mut attributes = Vec::with_capacity(pieces.len());
    for piece in pieces {
        let piece = piece.trim();
        let (kind, _) = piece.split_once('=')?;
        match kind.trim() {
            "" => return None,
            "OU" => {}
            _ => attributes.push(piece),
        }
    }
    Some(attributes)
}

/// One verified file as the content identity reads it: its path, length
/// and SHA256 hash.
pub(crate) struct Content<'a> {
    pub(crate) path: &'a str,
    pub(crate) length: u64,
    pub(crate) hash: [u8; 32],
}

/// Managed `ComputeObservedContentIdentity`: a SHA256 over a versioned
/// prefix, the file count and, per file in order, its upper-cased file
/// name's UTF-8 length and bytes, its length and its own hash. It names an
/// observed runtime instance; it is never compared with an allowlist.
pub(crate) fn content_identity(files: &[Content<'_>]) -> String {
    use sha2::{Digest, Sha256};
    let mut identity = Sha256::new();
    identity.update(b"OpenBlade.WindowsDriverApiTrust.v1\0");
    identity.update((files.len() as i32).to_le_bytes());
    for file in files {
        let name = paths::file_name(file.path).to_uppercase();
        identity.update((name.len() as i32).to_le_bytes());
        identity.update(name.as_bytes());
        identity.update((file.length as i64).to_le_bytes());
        identity.update(file.hash);
    }
    let digest: String = identity
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect();
    format!("SHA256:{digest}")
}

/// `content_identity` over each locked file's path, handle and length.
pub(crate) fn locked_identity<'a>(
    files: impl IntoIterator<Item = (&'a str, &'a std::fs::File, u64)>,
) -> std::io::Result<String> {
    let contents = files
        .into_iter()
        .map(|(path, file, length)| {
            Ok(Content {
                path,
                length,
                hash: content_hash(file, length)?,
            })
        })
        .collect::<std::io::Result<Vec<_>>>()?;
    Ok(content_identity(&contents))
}

/// The SHA256 of a verified file's `length` bytes, read from the handle that
/// has denied writers since before the file was verified. A range that another
/// user locked is read like the rest (`Unlocked`).
pub(crate) fn content_hash(file: &std::fs::File, length: u64) -> std::io::Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut hash = Sha256::new();
    let content = crate::windows_protected_path::Unlocked::new(file);
    if std::io::copy(&mut content.take(length), &mut hash)? != length {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "A locked driver API file changed while its identity was read.",
        ));
    }
    if file.metadata()?.len() != length {
        return Err(std::io::Error::other(
            "A locked driver API file changed during verification.",
        ));
    }
    Ok(hash.finalize().into())
}
