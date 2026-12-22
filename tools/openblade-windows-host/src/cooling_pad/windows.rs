//! The exact pad on this Windows host, C# `WindowsCoolingPadDeviceProvider`,
//! `WindowsCoolingPadHidSessionOpener`, `WindowsCoolingPadDiscoverySource`,
//! `CoolingPadControllerLease` and the protected storage of
//! `CoolingPadStateStore`.
//!
//! The pad has one control collection: USB `1532:0F43` interface 0, usage
//! 000C/0001, a 91-byte feature report, version 0200. Every check here is
//! about that accessory; laptop admission is no evidence for it.
#![allow(unsafe_code)]

use super::{
    Cancel, Fault,
    device::Device,
    runtime::{Connection, Provider},
    session::{End, Exchange, FeatureIo, Guard, Kind, REPORT, Refusal, Session},
    store::{Files, MAXIMUM_BYTES},
};
use crate::windows_protected_path as paths;
use openblade_platform_windows::{
    control_hid::{FeatureOperation, FeatureReport, HidAccess, HidDescriptor, HidHandle},
    controller_presence::cooling_pad::{self as controllers, Controllers},
};
use openblade_protocol::{RazerReport, ReportPayload, cooling_pad::Command};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    ffi::OsStr,
    fs::File,
    io::{self, Read as _, Write as _},
    path::PathBuf,
    ptr::null_mut,
    rc::Rc,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use windows_sys::{
    Wdk::Storage::FileSystem::{
        FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF,
        FILE_OPEN_REPARSE_POINT, FILE_WRITE_THROUGH,
    },
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, LocalFree},
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW,
                SDDL_REVISION_1,
            },
            GetWindowsAccountDomainSid,
        },
        Storage::FileSystem::{
            DELETE, FILE_ALL_ACCESS, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, READ_CONTROL,
        },
        UI::Shell::FOLDERID_ProgramData,
    },
};

/// `WindowsCoolingPadDeviceProvider.ExactIdentity`.
const EXACT: HidDescriptor = HidDescriptor {
    vendor_id: 0x1532,
    product_id: 0x0F43,
    usage_page: 0x000C,
    usage: 1,
    feature_report_byte_length: REPORT as u16,
    version_number: 0x0200,
};
const PAD_PATH: &str = "vid_1532&pid_0f43";
/// What a report still outstanding at its deadline gets to end after its
/// cancellation, before it is parked.
const CANCEL_GRACE: Duration = Duration::from_millis(250);

/// A 1532:0F43 collection without a feature report. The signed RC21-0230
/// firmware declares exactly one, on the control collection (its report
/// descriptor at 0x793A), so such a sibling cannot be the control channel.
fn is_input_only(descriptor: &HidDescriptor) -> bool {
    descriptor.vendor_id == EXACT.vendor_id
        && descriptor.product_id == EXACT.product_id
        && descriptor.feature_report_byte_length == 0
}

fn contains(path: &str, token: &str) -> bool {
    path.to_ascii_lowercase().contains(token)
}

/// The host's HID interfaces: their paths, and one metadata read, which opens
/// the collection with no access.
pub(crate) trait Interfaces {
    fn paths(&self) -> io::Result<Vec<String>>;
    fn describe(&self, path: &str) -> io::Result<HidDescriptor>;
}

struct WindowsInterfaces<'a>(&'a AtomicBool);

/// One scan, not canceled.
static WINDOWS: WindowsInterfaces<'static> = WindowsInterfaces(&NEVER);
static NEVER: AtomicBool = AtomicBool::new(false);

impl Interfaces for WindowsInterfaces<'_> {
    fn paths(&self) -> io::Result<Vec<String>> {
        crate::discovery::windows::hid_paths(self.0)
    }

    fn describe(&self, path: &str) -> io::Result<HidDescriptor> {
        HidHandle::open(path, HidAccess::Metadata)?.describe()
    }
}

/// `WindowsHyperBoostEligibilitySource.Observe`: whether the exact control
/// collection is present. A pad that is present but not exactly readable is
/// never absent.
///
/// Managed also opens every other HID interface with no access and counts one
/// that reports the exact identity under another path. Windows names an
/// interface after its hardware IDs, so only the pad's own are opened here.
pub(crate) fn observe(interfaces: &impl Interfaces) -> Connection {
    let Ok(paths) = interfaces.paths() else {
        return Connection::ObservationFailed;
    };
    let mut exact = 0;
    let mut present = false;
    for path in paths.iter().filter(|path| contains(path, PAD_PATH)) {
        present = true;
        let required = !contains(path, "&mi_01");
        match interfaces.describe(path) {
            Ok(EXACT) => exact += 1,
            Ok(found)
                if required
                    && !is_input_only(&found)
                    && (found.vendor_id, found.product_id, found.version_number)
                        != (EXACT.vendor_id, EXACT.product_id, EXACT.version_number) =>
            {
                return Connection::ObservationFailed;
            }
            Err(_) if required => return Connection::ObservationFailed,
            _ => {}
        }
    }
    match exact {
        0 if present => Connection::ObservationFailed,
        0 => Connection::Absent,
        1 => Connection::PresentExact,
        _ => Connection::Ambiguous,
    }
}

/// `observe` for a reader outside the pad's thread, abandoned once
/// `cancelled` is set. It opens the pad's interfaces with no access.
#[cfg(feature = "service-hyperboost-v1")]
#[cfg_attr(test, allow(dead_code))] // Tests inject the observation.
pub(crate) fn observe_host(cancelled: &AtomicBool) -> Connection {
    observe(&WindowsInterfaces(cancelled))
}

/// `ExactControlPaths`: the one exact control collection among the pad's
/// interface-0 collections. An unreadable one, or one with a feature report
/// that is not exact, blocks, as more than one exact one does.
fn exact_control_path(interfaces: &impl Interfaces) -> Option<String> {
    let mut exact = None;
    for path in interfaces.paths().ok()? {
        if !contains(&path, "vid_1532&pid_0f43&")
            || !(contains(&path, "&mi_00#") || contains(&path, "&mi_00&"))
        {
            continue;
        }
        let found = interfaces.describe(&path).ok()?;
        if found == EXACT {
            if exact.replace(path).is_some() {
                return None;
            }
        } else if !is_input_only(&found) {
            return None;
        }
    }
    exact
}

/// `CoolingPadAccessGuard.Check`: the selected collection is still the exact
/// one, and no program that could write the pad runs.
fn check(
    interfaces: &impl Interfaces,
    selected: &str,
    controllers: impl FnOnce() -> Controllers,
) -> Guard {
    let found = controllers();
    let same =
        exact_control_path(interfaces).is_some_and(|path| path.eq_ignore_ascii_case(selected));
    match found {
        _ if !same => Guard::DetectionFailed,
        Controllers::Unknown => Guard::DetectionFailed,
        Controllers::Present => Guard::Conflict,
        Controllers::Absent => Guard::Clear,
    }
}

struct PadReport<'a>(&'a RazerReport);

impl FeatureReport<REPORT> for PadReport<'_> {
    fn feature_report(&self) -> [u8; REPORT] {
        let mut report = [0; REPORT];
        report[1..].copy_from_slice(&self.0.encode());
        report
    }
}

/// One open control collection with the lease that admits its use. A request
/// still outstanding when it is dropped moves to `parked` with both, and
/// blocks a new session until it ends.
struct Channel {
    held: Option<Held>,
    parked: Rc<RefCell<Option<Held>>>,
}

struct Held {
    // The request's storage goes before the handle it was issued on.
    operation: Option<FeatureOperation<REPORT>>,
    handle: HidHandle,
    _lease: File,
}

impl Held {
    /// Whether no request is outstanding.
    fn ended(&mut self) -> bool {
        FeatureOperation::complete(&self.handle, &mut self.operation);
        self.operation.is_none()
    }

    fn run(
        &mut self,
        operation: io::Result<FeatureOperation<REPORT>>,
        deadline: Instant,
    ) -> End<(usize, [u8; REPORT])> {
        let failed = |pending, error: io::Error| End::Failed {
            pending,
            error: error.raw_os_error(),
        };
        let mut operation = match operation {
            Ok(operation) => operation,
            Err(error) => return failed(false, error),
        };
        if let Err(error) = operation.issue(&self.handle) {
            return failed(false, error);
        }
        self.operation = Some(operation);
        match FeatureOperation::wait(&self.handle, &mut self.operation, deadline) {
            Some(Ok(reply)) => End::Done(reply),
            Some(Err(error)) => failed(true, error),
            None => {
                let grace = Instant::now() + CANCEL_GRACE;
                FeatureOperation::drain(&self.handle, &mut self.operation, grace);
                End::Expired
            }
        }
    }
}

impl Channel {
    fn run(
        &mut self,
        operation: io::Result<FeatureOperation<REPORT>>,
        deadline: Instant,
    ) -> End<(usize, [u8; REPORT])> {
        match &mut self.held {
            Some(held) => held.run(operation, deadline),
            None => End::Failed {
                pending: false,
                error: None,
            },
        }
    }
}

impl FeatureIo for Channel {
    fn set(&mut self, report: &RazerReport, deadline: Instant) -> End<()> {
        match self.run(FeatureOperation::set(&PadReport(report)), deadline) {
            End::Done(_) => End::Done(()),
            End::Failed { pending, error } => End::Failed { pending, error },
            End::Expired => End::Expired,
        }
    }

    fn get(&mut self, deadline: Instant) -> End<(usize, [u8; REPORT])> {
        self.run(FeatureOperation::get(), deadline)
    }

    fn settle(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        if let Some(mut held) = self.held.take()
            && !held.ended()
        {
            *self.parked.borrow_mut() = Some(held);
        }
    }
}

/// The exact pad's session: the channel behind the fresh guard.
pub(crate) struct WindowsSession(Exchange<Channel, Box<dyn FnMut() -> Guard>>);

impl Session for WindowsSession {
    fn healthy(&self) -> bool {
        self.0.healthy()
    }

    fn execute(
        &mut self,
        command: &Command,
        admission: Option<&dyn Fn() -> bool>,
        set_only: bool,
        cancel: &Cancel,
    ) -> Result<Option<ReportPayload>, Refusal> {
        self.0.execute(command, admission, set_only, cancel)
    }
}

/// `WindowsCoolingPadDeviceProvider`, on the one thread that owns the pad.
#[derive(Default)]
pub(crate) struct WindowsProvider {
    parked: Rc<RefCell<Option<Held>>>,
}

impl Provider for WindowsProvider {
    type Session = WindowsSession;

    fn open(&mut self, cancel: &Cancel) -> Result<Option<Device<WindowsSession>>, Fault> {
        cancel.check()?;
        if let Some(held) = self.parked.borrow_mut().as_mut()
            && !held.ended()
        {
            return Ok(None);
        }
        self.parked.take();
        // Another OpenBlade process holds the pad, or its lease is unsafe.
        let Ok(lease) = machine_root().and_then(|root| controller_lease(&root)) else {
            return Ok(None);
        };
        let refused =
            |kind: Kind| Fault::refused(format!("Cooling-pad control is unavailable: {kind:?}."));
        let Some(path) = exact_control_path(&WINDOWS) else {
            return Err(refused(Kind::ConflictDetectionFailed));
        };
        match check(&WINDOWS, &path, controllers::read) {
            Guard::Clear => {}
            Guard::Conflict => return Err(refused(Kind::ConflictBlocked)),
            Guard::DetectionFailed => return Err(refused(Kind::ConflictDetectionFailed)),
        }
        let handle = HidHandle::open(&path, HidAccess::ReadWriteOrMetadata)
            .map_err(|_| refused(Kind::IdentityBlocked))?;
        // The identity again, on the handle every request will use.
        match handle.describe() {
            Ok(EXACT) => {}
            Ok(_) => return Err(refused(Kind::IdentityBlocked)),
            Err(_) => return Err(refused(Kind::NativeIoFailure)),
        }
        cancel.check()?;
        let identity = identity(&path);
        let channel = Channel {
            held: Some(Held {
                operation: None,
                handle,
                _lease: lease,
            }),
            parked: self.parked.clone(),
        };
        let guard: Box<dyn FnMut() -> Guard> =
            Box::new(move || check(&WINDOWS, &path, controllers::read));
        Ok(Some(Device::new(
            WindowsSession(Exchange::new(channel, guard)),
            identity,
        )))
    }

    fn observe(&mut self) -> Connection {
        observe(&WINDOWS)
    }
}

/// The pad's identity on this host: its hashed interface path, in upper case.
/// It is bound to the USB port and holds no serial.
fn identity(path: &str) -> String {
    Sha256::digest(path.to_ascii_uppercase().as_bytes())
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect()
}

/// A pinned directory, held with its ancestors so none can be replaced.
struct Pinned {
    directory: File,
    _ancestors: Vec<File>,
}

/// `%ProgramData%\OpenBlade`, exactly as setup protects it.
fn machine_root() -> io::Result<Pinned> {
    let path = machine_path()?;
    let (directory, ancestors, _) = paths::pin_root(&path)?;
    paths::require_ntfs(&directory)?;
    paths::verify_security(&directory, paths::Policy::ROOT)?;
    for (index, ancestor) in ancestors.iter().enumerate() {
        let policy = if index + 1 == ancestors.len() {
            paths::Policy::PROGRAM_DATA
        } else {
            paths::Policy::ANCESTOR
        };
        paths::verify_security(ancestor, policy)?;
    }
    Ok(Pinned {
        directory,
        _ancestors: ancestors,
    })
}

fn machine_path() -> io::Result<PathBuf> {
    let folder = crate::service_install_identity::known_folder(&FOLDERID_ProgramData)?;
    Ok(folder.join("OpenBlade"))
}

/// `CoolingPadControllerLease.OpenProtected`: the file every OpenBlade process
/// opens exclusively before it uses the pad. Vendor software takes no part.
fn controller_lease(root: &Pinned) -> io::Result<File> {
    let sddl: Vec<u16> = "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)"
        .encode_utf16()
        .chain([0])
        .collect();
    let mut descriptor = null_mut();
    // SAFETY: The string is terminated and Windows writes a LocalAlloc descriptor.
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    };
    if converted == 0 {
        return Err(io::Error::last_os_error());
    }
    let descriptor = paths::LocalDescriptor(descriptor);
    // The descriptor applies only on creation. An existing file is verified and
    // never repaired.
    let file = paths::open_relative_with_security(
        &root.directory,
        OsStr::new("cooling-pad-controller.lock"),
        FILE_GENERIC_READ | FILE_GENERIC_WRITE | READ_CONTROL,
        0,
        FILE_OPEN_IF,
        FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        Some(&descriptor),
    )?;
    paths::check_regular_file(&file)?;
    paths::verify_security(&file, paths::Policy::Setup { ace_flags: 0 })?;
    Ok(file)
}

/// `CoolingPadStateStore`'s own check of its directory and files: owned by
/// SYSTEM or Administrators, with full control for exactly those two. The
/// grants are normally inherited from the protected machine directory.
fn accepts_state(bytes: &[u8]) -> Option<bool> {
    let trusted = |sid: &[u8]| sid == paths::SYSTEM || sid == paths::ADMINISTRATORS;
    let owner = paths::sid(paths::section(bytes, 4)?)?;
    let acl = paths::section(bytes, 16)?;
    let mut entries = acl.get(8..usize::from(paths::word(acl, 2)?))?;
    let mut principals = [false; 2];
    for _ in 0..paths::word(acl, 4)? {
        let length = usize::from(paths::word(entries, 2)?);
        let entry = entries.get(..length)?;
        let principal = paths::sid(entry.get(8..)?)?;
        if entry[0] != 0
            || entry[1] & paths::INHERIT_ONLY_ACE != 0
            || paths::dword(entry, 4)? != FILE_ALL_ACCESS
            || !trusted(principal)
        {
            return Some(false);
        }
        let seen = &mut principals[usize::from(principal == paths::SYSTEM)];
        if std::mem::replace(seen, true) {
            return Some(false);
        }
        entries = &entries[length..];
    }
    Some(trusted(owner) && principals == [true, true])
}

type Verify = Box<dyn Fn(&File) -> io::Result<()> + Send>;
type OpenRoot = Box<dyn Fn() -> io::Result<Pinned> + Send>;

const DIRECTORY: &str = "cooling-pad";

/// The state directory, opened and verified again by every call: its machine
/// root, itself and the file. Nothing stays open between calls.
pub(crate) struct StateFiles {
    root: OpenRoot,
    verify: Verify,
}

impl StateFiles {
    /// `%ProgramData%\OpenBlade\cooling-pad`.
    pub(crate) fn machine() -> Self {
        Self {
            root: Box::new(machine_root),
            verify: Box::new(|file| paths::verify_descriptor(file, accepts_state)),
        }
    }

    /// Without `create`, None when the directory does not exist.
    fn directory(&self, create: bool) -> io::Result<Option<(Pinned, File)>> {
        let root = (self.root)()?;
        let opened = paths::open_relative(
            &root.directory,
            OsStr::new(DIRECTORY),
            // The same rights `pin_root` holds its leaf with.
            FILE_GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            if create { FILE_OPEN_IF } else { FILE_OPEN },
            FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        );
        let directory = match opened {
            Err(error) if paths::missing_leaf(&error) => return Ok(None),
            opened => opened?,
        };
        paths::directory_info(&directory)?;
        (self.verify)(&directory)?;
        Ok(Some((root, directory)))
    }

    fn file(
        &self,
        directory: &File,
        name: &str,
        access: u32,
        share: u32,
        disposition: u32,
    ) -> io::Result<Option<File>> {
        let options = FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_WRITE_THROUGH;
        let name = OsStr::new(name);
        let file = match paths::open_relative(directory, name, access, share, disposition, options)
        {
            Err(error) if paths::missing_leaf(&error) => return Ok(None),
            opened => opened?,
        };
        paths::check_regular_file(&file)?;
        (self.verify)(&file)?;
        Ok(Some(file))
    }

    fn remove(&self, directory: &File, name: &str) -> io::Result<()> {
        match self.file(directory, name, FILE_GENERIC_READ | DELETE, 0, FILE_OPEN)? {
            Some(file) => paths::mark_for_deletion(&file),
            None => Ok(()),
        }
    }
}

impl Files for StateFiles {
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        let Some((_root, directory)) = self.directory(false)? else {
            return Ok(None);
        };
        let access = FILE_GENERIC_READ;
        let Some(file) = self.file(&directory, name, access, FILE_SHARE_READ, FILE_OPEN)? else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        file.take(MAXIMUM_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        Ok(Some(bytes))
    }

    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let missing = || io::Error::from_raw_os_error(ERROR_FILE_NOT_FOUND as i32);
        let (_root, directory) = self.directory(true)?.ok_or_else(missing)?;
        // An unsafe target is refused, never replaced.
        drop(self.file(
            &directory,
            name,
            FILE_GENERIC_READ,
            FILE_SHARE_READ,
            FILE_OPEN,
        )?);
        let staged = format!("{name}.tmp");
        // Left by a service that ended while it wrote.
        self.remove(&directory, &staged)?;
        let access = FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE;
        let mut file = self
            .file(&directory, &staged, access, 0, FILE_CREATE)?
            .ok_or_else(missing)?;
        let written = file
            .write_all(bytes)
            .and_then(|()| file.sync_all())
            .and_then(|()| paths::rename_same_directory(&file, name, true));
        if written.is_err() {
            // The target still holds its previous bytes.
            let _ = paths::mark_for_deletion(&file);
        }
        written
    }

    fn delete(&self, name: &str) -> io::Result<()> {
        match self.directory(false)? {
            Some((_root, directory)) => self.remove(&directory, name),
            None => Ok(()),
        }
    }
}

/// `SecurityIdentifier.IsAccountSid`.
pub(crate) fn is_account_sid(text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let mut sid = null_mut();
    // SAFETY: The text is NUL-terminated and Windows writes a LocalAlloc SID.
    if unsafe { ConvertStringSidToSidW(wide.as_ptr(), &mut sid) } == 0 || sid.is_null() {
        return false;
    }
    // The largest SID.
    let mut domain = [0_u32; 17];
    let mut length = size_of_val(&domain) as u32;
    // SAFETY: The SID is live, and the aligned buffer has the stated size.
    let account =
        unsafe { GetWindowsAccountDomainSid(sid, domain.as_mut_ptr().cast(), &mut length) } != 0;
    // SAFETY: The SID came from ConvertStringSidToSidW.
    unsafe { LocalFree(sid) };
    account
}

#[cfg(test)]
#[path = "windows_tests.rs"]
mod tests;
