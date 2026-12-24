//! Real locks, taken as any user's read handle takes them.
use super::super::oplock_tests::Fixture;
use super::Unlocked;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::windows::{
        fs::{FileExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    thread,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_READ, LockFile,
};

/// As the custody holds a record.
fn held(path: &std::path::Path) -> File {
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .unwrap()
}

fn all(file: &File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    Unlocked::new(file).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// An exclusive lock of `length` bytes at `start`.
#[allow(unsafe_code)]
fn lock(reader: &File, start: u64, length: u64) {
    // SAFETY: The reader owns a live handle.
    let locked = unsafe {
        LockFile(
            reader.as_raw_handle(),
            start as u32,
            (start >> 32) as u32,
            length as u32,
            (length >> 32) as u32,
        )
    };
    assert_ne!(locked, 0);
}

/// Several views of a page and several reads, none of equal bytes.
fn pattern(length: usize) -> Vec<u8> {
    (0..length).map(|i| (i * 7 / 5 + i / 251) as u8).collect()
}

#[test]
fn an_exclusive_lock_anywhere_leaves_the_same_bytes() {
    let fixture = Fixture::new();
    let bytes = pattern(200_000);
    let path = fixture.0.join("record.bin");
    fs::write(&path, &bytes).unwrap();
    let file = held(&path);
    let size = bytes.len() as u64;
    for (start, length) in [
        (0, 1),
        (0, u64::MAX),
        (100_000, 1),
        (size - 1, 1),
        (size, 1),
        (size + 1, 1 << 40),
    ] {
        let reader = File::open(&path).unwrap();
        lock(&reader, start, length);
        assert!(all(&file).unwrap() == bytes, "lock {start}+{length}");
    }
    // A lock does fail an ordinary read.
    let reader = File::open(&path).unwrap();
    lock(&reader, 0, 1);
    assert!(file.seek_read(&mut [0; 1], 0).is_err());
}

#[test]
fn a_read_starts_at_the_file_s_start_and_leaves_off_where_a_caller_stops() {
    let fixture = Fixture::new();
    let path = fixture.file("record.bin");
    let file = held(&path);
    let reader = File::open(&path).unwrap();
    for locked in [false, true] {
        if locked {
            reader.try_lock().unwrap();
        }
        let mut read = Unlocked::new(&file);
        let mut some = [0; 4];
        read.read_exact(&mut some).unwrap();
        assert_eq!(&some, b"reco");
        // Another read of the same handle does not move this one.
        assert_eq!(all(&file).unwrap(), b"record");
        read.read_exact(&mut some[..2]).unwrap();
        assert_eq!(&some[..2], b"rd");
        assert_eq!(read.read(&mut some).unwrap(), 0);
    }
}

/// A lock that waits for another one is granted when that one goes, so no
/// moment without a lock has to come.
#[test]
fn a_waiting_lock_that_is_granted_during_the_reads_fails_none() {
    let fixture = Fixture::new();
    let path = fixture.file("record.bin");
    let file = held(&path);
    let first = File::open(&path).unwrap();
    first.try_lock().unwrap();
    let second = File::open(&path).unwrap();
    // Nothing fails inside the scope, which would wait for the lock forever.
    let reads = thread::scope(|scope| {
        let waiting = scope.spawn(|| second.lock().unwrap());
        let mut reads = vec![all(&file)];
        first.unlock().unwrap();
        while !waiting.is_finished() {
            reads.push(all(&file));
        }
        reads
    });
    for read in reads {
        assert_eq!(read.unwrap(), b"record");
    }
    assert!(first.try_lock().is_err());
    assert_eq!(all(&file).unwrap(), b"record");
}

#[test]
fn an_empty_file_reads_as_empty_under_a_lock() {
    let fixture = Fixture::new();
    let path = fixture.0.join("empty.bin");
    fs::write(&path, b"").unwrap();
    let file = held(&path);
    let reader = File::open(&path).unwrap();
    reader.try_lock().unwrap();
    assert_eq!(all(&file).unwrap(), b"");
}

/// Only a lock is read past. A folder has a size of its own but no bytes, and
/// a handle may lack the right to read.
#[test]
fn another_failure_is_reported() {
    let fixture = Fixture::new();
    let path = fixture.file("record.bin");
    let folder = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(&fixture.0)
        .unwrap();
    assert_eq!(
        all(&folder).unwrap_err().raw_os_error(),
        folder.seek_read(&mut [0; 8], 0).unwrap_err().raw_os_error()
    );
    let writer = OpenOptions::new().append(true).open(&path).unwrap();
    assert_eq!(
        all(&writer).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
}
