//! Reading a held file past another handle's byte-range lock.
//!
//! Every user may read the native package store, and read access is enough to
//! lock a byte range of a file exclusively. Such a lock fails every other
//! handle's `ReadFile` with `ERROR_LOCK_VIOLATION`, whatever the share modes,
//! for as long as its owner likes, and one that waits is granted as soon as
//! the range is free. NTFS applies byte-range locks to `ReadFile` and
//! `WriteFile` alone, never to a mapped view, so what a lock refuses is read
//! through a view of the same handle: the file's own bytes, at once. No read
//! here waits or repeats, and no other failure is passed over.
use std::{
    ffi::c_void,
    fs::File,
    io::{self, Read},
    os::windows::{
        fs::FileExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr,
};
use windows_sys::Win32::{
    Foundation::ERROR_LOCK_VIOLATION,
    System::{
        Diagnostics::Debug::ReadProcessMemory,
        Memory::{
            CreateFileMappingW, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
            PAGE_READONLY, UnmapViewOfFile,
        },
        Threading::GetCurrentProcess,
    },
};

/// Reads `file` from its start, whatever its shared file position is. The
/// caller holds the file without write sharing, so it does not change
/// between two reads.
pub(crate) struct Unlocked<'a> {
    file: &'a File,
    position: u64,
    /// The file's view, from the first read that a lock refused.
    view: Option<View>,
}

impl<'a> Unlocked<'a> {
    pub(crate) fn new(file: &'a File) -> Self {
        Self {
            file,
            position: 0,
            view: None,
        }
    }
}

impl Read for Unlocked<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = match &self.view {
            Some(view) => view.read(buffer, self.position)?,
            None => match self.file.seek_read(buffer, self.position) {
                Err(error) if error.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) => self
                    .view
                    .insert(View::new(self.file)?)
                    .read(buffer, self.position)?,
                result => result?,
            },
        };
        self.position += read as u64;
        Ok(read)
    }
}

/// A read-only view of a whole file.
struct View {
    /// Null for an empty file, which cannot be mapped.
    base: MEMORY_MAPPED_VIEW_ADDRESS,
    length: u64,
}

impl View {
    #[allow(unsafe_code)]
    fn new(file: &File) -> io::Result<Self> {
        let mut view = Self {
            base: MEMORY_MAPPED_VIEW_ADDRESS {
                Value: ptr::null_mut(),
            },
            length: file.metadata()?.len(),
        };
        if view.length == 0 {
            return Ok(view);
        }
        // SAFETY: The file owns a live handle. The mapping takes the file's
        // own size, has no name and default security.
        let mapping = unsafe {
            CreateFileMappingW(
                file.as_raw_handle(),
                ptr::null(),
                PAGE_READONLY,
                0,
                0,
                ptr::null(),
            )
        };
        if mapping.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: The call returned a new handle, which is owned here. The
        // view outlives it.
        let mapping = unsafe { OwnedHandle::from_raw_handle(mapping) };
        // SAFETY: The mapping is live, and the view covers all of it.
        view.base = unsafe { MapViewOfFile(mapping.as_raw_handle(), FILE_MAP_READ, 0, 0, 0) };
        if view.base.Value.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(view)
    }

    /// Copies what the file has at `position`. The system copies it, so a
    /// page the disk cannot supply is an error, not an exception.
    #[allow(unsafe_code)]
    fn read(&self, buffer: &mut [u8], position: u64) -> io::Result<usize> {
        let left = usize::try_from(self.length.saturating_sub(position)).unwrap_or(usize::MAX);
        let wanted = buffer.len().min(left);
        if wanted == 0 {
            return Ok(0);
        }
        let mut copied = 0;
        // SAFETY: The range lies inside the live view, and the buffer holds
        // at least `wanted` bytes.
        if unsafe {
            ReadProcessMemory(
                GetCurrentProcess(),
                self.base
                    .Value
                    .cast::<u8>()
                    .add(position as usize)
                    .cast::<c_void>(),
                buffer.as_mut_ptr().cast(),
                wanted,
                &mut copied,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(copied)
    }
}

impl Drop for View {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if !self.base.Value.is_null() {
            // SAFETY: The view is live and is unmapped once.
            unsafe { UnmapViewOfFile(self.base) };
        }
    }
}

#[cfg(test)]
#[path = "unlocked_read_tests.rs"]
mod tests;
