//! `pin_root` on real NTFS fixtures in a private directory under the
//! temporary directory. Every open, share, rename and reparse rule is the
//! system's; only the fixture tree is created or changed.
use super::*;
use std::{
    fs,
    io::Read,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::{
    Wdk::Storage::FileSystem::{
        FILE_ACCESS_INFORMATION, FILE_NON_DIRECTORY_FILE, FileAccessInformation,
        NtQueryInformationFile,
    },
    Win32::{
        Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION},
        System::IO::IO_STATUS_BLOCK,
    },
};

/// `<temp>\OpenBlade.PinFixture-*\a\b`, with `b` as the pinned leaf.
struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let name = format!(
            "OpenBlade.PinFixture-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let fixture = Self(long_temp_dir().join(name));
        fs::create_dir_all(fixture.leaf()).unwrap();
        fixture
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.0.join(relative)
    }

    fn leaf(&self) -> PathBuf {
        self.path(r"a\b")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// What a standard user can do to any directory it may list: hold it for
/// reading and share nothing.
fn hold_sharing_nothing(path: &Path) -> File {
    OpenOptions::new()
        .read(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .unwrap()
}

fn granted_access(file: &File) -> u32 {
    let mut info = FILE_ACCESS_INFORMATION::default();
    let mut status_block = IO_STATUS_BLOCK::default();
    // SAFETY: The file owns a live handle and info is writable for the call.
    let status = unsafe {
        NtQueryInformationFile(
            file.as_raw_handle(),
            &mut status_block,
            (&raw mut info).cast(),
            size_of::<FILE_ACCESS_INFORMATION>() as u32,
            FileAccessInformation,
        )
    };
    assert!(status >= 0, "NTSTATUS {status:#x}");
    info.AccessFlags
}

fn descriptor_bytes(file: &File) -> Vec<u8> {
    let descriptor = retain_descriptor(file).unwrap();
    // SAFETY: Windows allocated this self-relative descriptor and reports its size.
    let size = unsafe { GetSecurityDescriptorLength(descriptor.0) } as usize;
    // SAFETY: The allocation stays owned by descriptor until after the copy.
    unsafe { slice::from_raw_parts(descriptor.0.cast(), size) }.to_vec()
}

fn junction(link: &Path, target: &Path) {
    let status = Command::new("cmd")
        .args(["/D", "/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(status.status.success(), "{status:?}");
}

fn os_error(result: io::Result<impl Sized>) -> Option<i32> {
    result.err().and_then(|error| error.raw_os_error())
}

#[test]
fn ancestors_are_attribute_only_and_only_the_leaf_is_share_accounted() {
    let fixture = Fixture::new();
    let (leaf, ancestors, _) = pin_root(&fixture.leaf()).unwrap();
    assert!(ancestors.len() >= 3, "drive, fixture and a");
    for ancestor in &ancestors {
        assert_eq!(granted_access(ancestor), ANCESTOR_ACCESS);
    }
    assert_eq!(granted_access(&leaf), FILE_GENERIC_READ);
}

#[test]
fn a_held_ancestor_does_not_fail_the_pin() {
    let fixture = Fixture::new();
    let _fixture_hold = hold_sharing_nothing(&fixture.0);
    let _parent_hold = hold_sharing_nothing(&fixture.path("a"));
    let (leaf, ancestors, info) = pin_root(&fixture.leaf()).unwrap();
    assert_eq!(
        file_identity(&directory_info(&leaf).unwrap()),
        file_identity(&info)
    );
    assert!(ancestors.iter().all(|a| directory_info(a).is_ok()));
}

#[test]
fn a_held_leaf_remains_contention() {
    let fixture = Fixture::new();
    let hold = hold_sharing_nothing(&fixture.leaf());
    assert_eq!(
        os_error(pin_root(&fixture.leaf())),
        Some(ERROR_SHARING_VIOLATION as i32)
    );
    drop(hold);
    pin_root(&fixture.leaf()).unwrap();
}

#[test]
fn the_held_pin_refuses_rename_and_delete_of_the_leaf_and_every_ancestor() {
    let fixture = Fixture::new();
    let pin = pin_root(&fixture.leaf()).unwrap();
    // The leaf's own pin withholds delete sharing.
    assert_eq!(
        os_error(fs::rename(fixture.leaf(), fixture.path(r"a\moved"))),
        Some(ERROR_SHARING_VIOLATION as i32)
    );
    assert_eq!(
        os_error(fs::remove_dir(fixture.leaf())),
        Some(ERROR_SHARING_VIOLATION as i32)
    );
    // An ancestor has the open leaf below it.
    assert_eq!(
        os_error(fs::rename(fixture.path("a"), fixture.path("moved"))),
        Some(ERROR_ACCESS_DENIED as i32)
    );
    let mut moved_name = fixture.0.file_name().unwrap().to_owned();
    moved_name.push(".moved");
    let fixture_moved = fixture.0.with_file_name(moved_name);
    assert_eq!(
        os_error(fs::rename(&fixture.0, &fixture_moved)),
        Some(ERROR_ACCESS_DENIED as i32)
    );
    assert!(fs::remove_dir(fixture.path("a")).is_err());
    drop(pin);
    fs::rename(fixture.path("a"), fixture.path("moved")).unwrap();
}

#[test]
fn an_ancestor_moved_before_the_leaf_opens_is_refused() {
    let fixture = Fixture::new();
    let leaf = fixture.leaf();
    // The drive, then every component down to a.
    let through_a = leaf.components().count() - 2;
    let mut moved = false;
    let error = pin_root_observed(&leaf, |count| {
        if count == through_a {
            fs::rename(fixture.path("a"), fixture.path("a.moved")).unwrap();
            moved = true;
        }
    })
    .err()
    .unwrap();
    assert!(moved);
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(
        error.to_string(),
        "configuration path does not name the pinned directory"
    );
}

#[test]
fn a_held_ancestor_replaced_before_the_leaf_opens_is_refused() {
    // <fixture>\p\n\b. Once n is open, move n out of p, move p aside, put a
    // new p in its place and n back into it. The leaf opened through n then
    // has the requested final path, but the held p handle is p.old.
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.path(r"p\n\b")).unwrap();
    let leaf = fixture.path(r"p\n\b");
    let through_n = leaf.components().count() - 2;
    let mut swapped = false;
    let error = pin_root_observed(&leaf, |count| {
        if count == through_n {
            fs::rename(fixture.path(r"p\n"), fixture.path("n.out")).unwrap();
            fs::rename(fixture.path("p"), fixture.path("p.old")).unwrap();
            fs::create_dir(fixture.path("p")).unwrap();
            fs::rename(fixture.path("n.out"), fixture.path(r"p\n")).unwrap();
            swapped = true;
        }
    })
    .err()
    .unwrap();
    assert!(swapped);
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(
        error.to_string(),
        "a pinned configuration ancestor is not on the configuration path"
    );
    // The rebuilt chain itself is ordinary: a fresh pin admits it.
    pin_root(&leaf).unwrap();
}

#[test]
fn a_short_name_alias_is_refused_and_ascii_case_is_not_an_alias() {
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

    let fixture = Fixture::new();
    let upper = PathBuf::from(fixture.leaf().to_str().unwrap().replace(r"\a\b", r"\A\B"));
    pin_root(&upper).unwrap();
    // Long names have 8.3 aliases only where the volume creates them.
    let leaf = fixture.path(r"a\long-leaf-directory");
    fs::create_dir(&leaf).unwrap();
    let long: Vec<u16> = leaf.as_os_str().encode_wide().chain([0]).collect();
    let mut short = [0u16; 1024];
    // SAFETY: long is NUL-terminated and short is writable for its length.
    let len = unsafe { GetShortPathNameW(long.as_ptr(), short.as_mut_ptr(), short.len() as u32) }
        as usize;
    assert!(len > 0 && len < short.len());
    let short = PathBuf::from(String::from_utf16(&short[..len]).unwrap());
    // The whole path aliased, and the leaf's own name alone, which only the
    // leaf's final-path check can see: its parent is on the requested path.
    let leaf_alone = fixture.path("a").join(short.file_name().unwrap());
    for alias in [short.clone(), leaf_alone] {
        if alias != leaf {
            assert_eq!(
                pin_root(&alias).err().unwrap().to_string(),
                "configuration path does not name the pinned directory",
                "{alias:?}"
            );
        }
    }
    pin_root(&leaf).unwrap();
}

#[test]
fn reparse_ancestors_and_leaves_are_refused_through_attribute_only_opens() {
    let fixture = Fixture::new();
    junction(&fixture.path("j"), &fixture.path("a"));
    let expected = "configuration path component is not a plain disk directory";
    for path in [fixture.path(r"j\b"), fixture.path("j")] {
        let error = pin_root(&path).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{path:?}");
        assert_eq!(error.to_string(), expected, "{path:?}");
    }
}

#[test]
fn trust_checks_read_the_real_descriptor_through_attribute_only_ancestors() {
    let fixture = Fixture::new();
    fs::write(fixture.path(r"a\record.bin"), b"anchor record").unwrap();
    let (leaf, ancestors, info) = pin_root(&fixture.leaf()).unwrap();
    // Each ancestor returns the same owner and DACL as a read handle opened
    // by path, so the owner and DACL policies judge the real descriptor.
    let mut path = fixture.leaf();
    for ancestor in ancestors.iter().rev() {
        path.pop();
        let read = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&path)
            .unwrap();
        assert_eq!(
            descriptor_bytes(ancestor),
            descriptor_bytes(&read),
            "{path:?}"
        );
        let ancestor_info = directory_info(ancestor).unwrap();
        assert_eq!(
            ancestor_info.dwVolumeSerialNumber,
            info.dwVolumeSerialNumber
        );
    }
    // The fixture belongs to the current user, which no ancestor policy trusts.
    let parent = ancestors.last().unwrap();
    for policy in [Policy::ANCESTOR, Policy::PROGRAM_DATA, Policy::ROOT] {
        let error = verify_security(parent, policy).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(
            error.to_string(),
            "untrusted configuration security descriptor"
        );
    }
    // The NTFS requirement reads volume information through the drive pin.
    require_ntfs(&ancestors[0]).unwrap();
    require_ntfs(&leaf).unwrap();
    // A relative open through an attribute-only ancestor, as the mailbox
    // anchor and the candidate scratch ancestor use.
    let mut record = open_relative(
        parent,
        OsStr::new("record.bin"),
        FILE_GENERIC_READ,
        FILE_SHARE_READ,
        FILE_OPEN,
        FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
    )
    .unwrap();
    check_regular_file(&record).unwrap();
    let mut bytes = Vec::new();
    record.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"anchor record");
}
