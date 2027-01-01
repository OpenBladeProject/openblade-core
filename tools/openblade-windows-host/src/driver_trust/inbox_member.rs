//! The test-compiled half of managed `WindowsInboxAudioTrust.VerifyFile`
//! for the THX base-audio diagnostic: the member's size bound, its
//! `name:SHA256` identity, and the order of the content read and the Windows
//! catalog hash. `windows::base_audio` supplies the open file and the
//! Windows hash ([`MemberHash`]).
//!
//! Managed reads the whole member for its identity and then sets the
//! position back to the start before `CryptCATAdminCalcHashFromFileHandle2`
//! hashes the same handle; [`identify`] keeps that order, so the Windows
//! hash never starts at the end of the file.
use std::io::{self, Read, Seek, SeekFrom};

use sha2::{Digest, Sha256};

/// Managed `WindowsInboxAudioTrust`'s member size bound.
pub(crate) const MAXIMUM_INBOX_MEMBER: u64 = 64 * 1024 * 1024;

/// A managed exception of the base-audio catalog checks, by kind.
#[derive(Debug)]
pub(crate) enum CatalogFault {
    /// A path, reparse, open or read failure: managed's `IOException`
    /// family, from the Windows error when there is one.
    File(io::Error),
    /// `Win32Exception` with its Windows error.
    Windows(u32),
    /// `CryptographicException` with its message.
    Untrusted(String),
    /// `InvalidDataException` with its message.
    Invalid(String),
}

/// The Windows catalog hash of an open member, computed from the file's
/// current position as the handle-based Windows API reads it, with the
/// catalog context it was computed in.
pub(crate) trait MemberHash<F> {
    type Context;
    fn member_hash(&self, file: &mut F) -> Result<(Self::Context, [u8; 32]), CatalogFault>;
}

/// The SHA-256 of a file's whole content in upper-case hex
/// (`Convert.ToHexString(SHA256.HashData(file))` from the start).
pub(crate) fn sha256_hex(file: &mut (impl Read + Seek)) -> Result<String, CatalogFault> {
    file.seek(SeekFrom::Start(0)).map_err(CatalogFault::File)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(CatalogFault::File)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    Ok(hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect())
}

/// Managed `VerifyFile` up to its catalog search: the size bound, the
/// `name:SHA256` identity, then the Windows hash of the same open file from
/// its start, with the context Windows computed it in.
pub(crate) fn identify<F: Read + Seek, W: MemberHash<F>>(
    name: &str,
    length: u64,
    file: &mut F,
    windows: &W,
) -> Result<(String, W::Context, [u8; 32]), CatalogFault> {
    if !(1..=MAXIMUM_INBOX_MEMBER).contains(&length) {
        return Err(CatalogFault::Invalid(
            "Unexpected inbox audio member size.".into(),
        ));
    }
    let identity = format!("{name}:{}", sha256_hex(file)?);
    // Managed `file.Position = 0`: the identity read left the file at its end.
    file.seek(SeekFrom::Start(0)).map_err(CatalogFault::File)?;
    let (context, hash) = windows.member_hash(file)?;
    Ok((identity, context, hash))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, io::Cursor};

    /// Hashes from the current position, as the handle-based API does, and
    /// records where each call started.
    #[derive(Default)]
    struct FromPosition(RefCell<Vec<u64>>);

    impl MemberHash<Cursor<Vec<u8>>> for FromPosition {
        type Context = ();

        fn member_hash(&self, file: &mut Cursor<Vec<u8>>) -> Result<((), [u8; 32]), CatalogFault> {
            self.0.borrow_mut().push(file.position());
            let mut rest = Vec::new();
            file.read_to_end(&mut rest).map_err(CatalogFault::File)?;
            Ok(((), Sha256::digest(&rest).into()))
        }
    }

    #[test]
    fn the_windows_hash_reads_the_member_from_its_start() {
        let content = b"inbox audio member".to_vec();
        let mut file = Cursor::new(content.clone());
        file.set_position(5);
        let windows = FromPosition::default();
        let (identity, (), hash) = identify("sdcaclass.inf", 18, &mut file, &windows).unwrap();
        // One Windows hash, after the identity read, from the start.
        assert_eq!(*windows.0.borrow(), [0]);
        assert_eq!(hash, <[u8; 32]>::from(Sha256::digest(&content)));
        assert_eq!(
            identity,
            format!(
                "sdcaclass.inf:{}",
                sha256_hex(&mut Cursor::new(content)).unwrap()
            )
        );
        assert!(
            identity[14..]
                .chars()
                .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
        );
    }

    #[test]
    fn an_empty_or_oversized_member_is_refused_before_any_hash() {
        for length in [0, MAXIMUM_INBOX_MEMBER + 1] {
            let windows = FromPosition::default();
            let fault = identify("x.sys", length, &mut Cursor::new(vec![1]), &windows).unwrap_err();
            assert!(
                matches!(fault, CatalogFault::Invalid(message) if message == "Unexpected inbox audio member size.")
            );
            assert!(windows.0.borrow().is_empty());
        }
        let windows = FromPosition::default();
        assert!(
            identify(
                "x.sys",
                MAXIMUM_INBOX_MEMBER,
                &mut Cursor::new(vec![1]),
                &windows
            )
            .is_ok()
        );
    }
}
