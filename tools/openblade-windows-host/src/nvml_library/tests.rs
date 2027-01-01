//! The NVML gate's decisions over a scripted `Machine`: which nvml.dll it
//! admits, why it refuses one, that a refusal never loads the library, that
//! the System32 loader stub is never touched, that the verified file stays
//! held until it is mapped, and when a refusal is verified again. No test
//! loads nvml.dll, reads a display adapter or calls WinVerifyTrust.

use super::{Gate, Machine, REFUSAL_LIFETIME, Refusal, Stamp};
use crate::driver_trust::{Reject, package::Registry, reject};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    io,
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const WINDOWS: &str = r"C:\Windows";
/// The System32 loader stub, which the gate must never open or load.
const STUB: &str = r"C:\Windows\System32\nvml.dll";
const SERVICE: &str = r"SYSTEM\CurrentControlSet\Services\nvlddmkm";
const PACKAGE: &str =
    r"C:\Windows\System32\DriverStore\FileRepository\nvrzi.inf_amd64_0123456789abcdef";
/// NVML's implementation in that package.
const LIBRARY: &str =
    r"C:\Windows\System32\DriverStore\FileRepository\nvrzi.inf_amd64_0123456789abcdef\nvml.dll";
const IMAGE_VALUE: &str = r"\SystemRoot\System32\DriverStore\FileRepository\nvrzi.inf_amd64_0123456789abcdef\nvlddmkm.sys";
/// The adapter's D3DKMT driver store, in the form this host reports it.
const ADAPTER_STORE: &str =
    r"\SystemRoot\System32\DriverStore\FileRepository\nvrzi.inf_amd64_0123456789abcdef";
const OTHER_PACKAGE: &str =
    r"C:\Windows\System32\DriverStore\FileRepository\nvrzi.inf_amd64_fedcba9876543210";
/// The subject this host's NVIDIA driver 621.24 nvml.dll is signed with.
const NVIDIA: &str =
    "CN=NVIDIA Corporation, OU=1004yx4, O=NVIDIA Corporation, L=Santa Clara, S=California, C=US";
const MODULE: u32 = 0x4e56;
const TEMPERATURE: &str = "GPU temperature reader";
const OFFSETS: &str = "GPU clock-offset backend";

fn image() -> String {
    format!(r"{PACKAGE}\nvlddmkm.sys")
}

fn stamp(written: u64) -> Stamp {
    Stamp {
        length: 1_555_688,
        created: 1,
        written,
    }
}

/// A held library: it counts itself live until dropped.
struct Hold(Rc<Cell<usize>>);

impl Drop for Hold {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

/// An installed NVIDIA DCH display driver whose package holds a trusted,
/// NVIDIA-signed nvml.dll in its catalog and whose adapter runs from that
/// package, as scripted state, and the calls the gate made.
struct Fake {
    registry: RefCell<HashMap<String, Registry>>,
    stamps: RefCell<HashMap<String, Stamp>>,
    /// The NVIDIA adapters' driver stores, or None for a failed read.
    adapters: RefCell<Option<Vec<String>>>,
    catalogs: RefCell<Vec<String>>,
    /// The verified signer, or None for a file Windows does not trust.
    signer: RefCell<Option<String>>,
    member: Cell<bool>,
    loadable: Cell<bool>,
    /// What `GetModuleFileNameW` reports for the loaded module.
    module_path: RefCell<String>,
    /// A module mapped from the library's path by someone else.
    foreign: Cell<Option<usize>>,
    mapped_fails: Cell<bool>,
    /// The references loads took and frees have not released.
    references: Cell<usize>,
    /// A module a free leaves mapped, as a pinned one is.
    pinned: Cell<bool>,
    live: Rc<Cell<usize>>,
    holds: Cell<usize>,
    /// Every path a stamp, hold, membership, mapping or load named.
    touched: RefCell<Vec<String>>,
    /// Each membership check's catalog and how many holds were live at it.
    memberships: RefCell<Vec<(String, usize)>>,
    /// Each load's path and how many holds were live at it.
    loads: RefCell<Vec<(String, usize)>>,
    freed: Cell<usize>,
}

impl Fake {
    fn installed() -> Self {
        let fake = Self {
            registry: RefCell::default(),
            stamps: RefCell::default(),
            adapters: RefCell::new(Some(vec![ADAPTER_STORE.into()])),
            catalogs: RefCell::new(vec!["NV_DISP.CAT".into()]),
            signer: RefCell::new(Some(NVIDIA.into())),
            member: Cell::new(true),
            loadable: Cell::new(true),
            module_path: RefCell::new(LIBRARY.to_uppercase()),
            foreign: Cell::new(None),
            mapped_fails: Cell::new(false),
            references: Cell::new(0),
            pinned: Cell::new(false),
            live: Rc::default(),
            holds: Cell::new(0),
            touched: RefCell::default(),
            memberships: RefCell::default(),
            loads: RefCell::default(),
            freed: Cell::new(0),
        };
        fake.set("Type", Registry::Number(1));
        fake.set("ImagePath", Registry::Text(IMAGE_VALUE.into()));
        fake.set_stamp(STUB, Some(stamp(1)));
        fake.set_stamp(LIBRARY, Some(stamp(1)));
        fake.set_stamp(&image(), Some(stamp(1)));
        fake
    }

    fn set(&self, name: &str, value: Registry) {
        self.registry.borrow_mut().insert(name.into(), value);
    }

    fn set_stamp(&self, path: &str, stamp: Option<Stamp>) {
        let mut stamps = self.stamps.borrow_mut();
        match stamp {
            Some(stamp) => stamps.insert(path.to_uppercase(), stamp),
            None => stamps.remove(&path.to_uppercase()),
        };
    }

    fn signer(&self, signer: Option<&str>) {
        *self.signer.borrow_mut() = signer.map(str::to_owned);
    }

    fn adapters(&self, adapters: Option<&[&str]>) {
        *self.adapters.borrow_mut() =
            adapters.map(|adapters| adapters.iter().map(|&a| a.to_owned()).collect());
    }

    /// The temperature reader's open, resolving the module itself.
    fn open(&self, gate: &Gate, now: Instant) -> Result<u32, Refusal> {
        self.open_for(gate, now, TEMPERATURE, true)
    }

    fn open_for(
        &self,
        gate: &Gate,
        now: Instant,
        caller: &'static str,
        resolves: bool,
    ) -> Result<u32, Refusal> {
        gate.open(self, now, caller, |module| resolves.then_some(*module))
    }

    fn loads(&self) -> usize {
        self.loads.borrow().len()
    }

    fn touch(&self, path: &str) {
        self.touched.borrow_mut().push(path.into());
    }
}

impl Machine for Fake {
    type Hold = Hold;
    type Library = u32;

    fn windows(&self) -> io::Result<String> {
        Ok(WINDOWS.into())
    }

    fn registry(&self, key: &str, name: &str) -> io::Result<Registry> {
        assert_eq!(key, SERVICE);
        let registry = self.registry.borrow();
        if registry.is_empty() {
            return Ok(Registry::NoKey);
        }
        Ok(registry.get(name).cloned().unwrap_or(Registry::NoValue))
    }

    fn adapter_packages(&self) -> io::Result<Vec<String>> {
        self.adapters
            .borrow()
            .clone()
            .ok_or_else(|| io::Error::other("D3DKMTEnumAdapters2 failed (0xC0000001)."))
    }

    fn stamp(&self, path: &str) -> io::Result<Option<Stamp>> {
        self.touch(path);
        Ok(self.stamps.borrow().get(&path.to_uppercase()).copied())
    }

    fn catalogs(&self, _: &str) -> io::Result<Vec<String>> {
        Ok(self.catalogs.borrow().clone())
    }

    fn hold(&self, path: &str) -> Result<(Hold, String), Reject> {
        self.touch(path);
        self.holds.set(self.holds.get() + 1);
        if !self.stamps.borrow().contains_key(&path.to_uppercase()) {
            return Err(reject(
                "FileMissing",
                "The system cannot find the file specified.",
            ));
        }
        let Some(signer) = self.signer.borrow().clone() else {
            return Err(reject(
                "FileUntrusted",
                "Windows rejected driver API file trust (0x800B0100).",
            ));
        };
        self.live.set(self.live.get() + 1);
        Ok((Hold(self.live.clone()), signer))
    }

    fn verify_catalog(&self, catalog: &str, _: &Hold) -> io::Result<()> {
        self.memberships
            .borrow_mut()
            .push((catalog.into(), self.live.get()));
        if self.member.get() {
            Ok(())
        } else {
            Err(io::Error::other(
                "Windows rejected driver catalog member trust (0x800B0100).",
            ))
        }
    }

    fn mapped(&self, path: &str) -> io::Result<Option<usize>> {
        self.touch(path);
        if self.mapped_fails.get() {
            return Err(io::Error::other("Access is denied."));
        }
        Ok(self
            .foreign
            .get()
            .or((self.references.get() > 0).then_some(MODULE as usize)))
    }

    fn load(&self, path: &str) -> io::Result<u32> {
        self.touch(path);
        self.loads.borrow_mut().push((path.into(), self.live.get()));
        if self.loadable.get() {
            self.references.set(self.references.get() + 1);
            Ok(MODULE)
        } else {
            Err(io::Error::other("The specified module could not be found."))
        }
    }

    fn address(&self, library: &u32) -> usize {
        *library as usize
    }

    fn module_path(&self, library: &u32) -> io::Result<String> {
        assert_eq!(*library, MODULE);
        Ok(self.module_path.borrow().clone())
    }

    fn free(&self, library: u32) {
        assert_eq!(library, MODULE);
        if !self.pinned.get() {
            self.references.set(self.references.get() - 1);
        }
        self.freed.set(self.freed.get() + 1);
    }
}

fn refused(result: Result<u32, Refusal>) -> (&'static str, &'static str) {
    let refusal = result.expect_err("the gate refuses");
    (refusal.stage, refusal.reason)
}

#[test]
fn the_package_implementation_is_loaded_while_held_and_the_system32_stub_never_is() {
    let (fake, gate) = (Fake::installed(), Gate::new());
    assert_eq!(fake.open(&gate, Instant::now()), Ok(MODULE));
    // The implementation is mapped by its full path while the verified file
    // is still held, and its membership is checked while it is held.
    assert_eq!(*fake.loads.borrow(), [(LIBRARY.to_owned(), 1)]);
    assert_eq!(
        *fake.memberships.borrow(),
        [(format!(r"{PACKAGE}\NV_DISP.CAT"), 1)]
    );
    assert_eq!((fake.live.get(), fake.freed.get()), (0, 0));

    // A renewed certificate that changes or drops the organizational unit
    // is the same publisher.
    for signer in [
        "CN=NVIDIA Corporation, O=NVIDIA Corporation, L=Santa Clara, S=California, C=US",
        "CN=NVIDIA Corporation, OU=2-J, O=NVIDIA Corporation, L=Santa Clara, S=California, C=US",
    ] {
        fake.signer(Some(signer));
        assert_eq!(fake.open(&gate, Instant::now()), Ok(MODULE), "{signer}");
    }
    assert!(
        fake.touched
            .borrow()
            .iter()
            .all(|path| !path.eq_ignore_ascii_case(STUB)),
        "{:?}",
        fake.touched.borrow()
    );
}

#[test]
fn the_adapter_driver_store_must_be_the_display_service_package() {
    let case = |adapters: Option<&[&str]>| {
        let fake = Fake::installed();
        fake.adapters(adapters);
        let result = fake.open(&Gate::new(), Instant::now());
        if result.is_err() {
            assert_eq!((fake.holds.get(), fake.loads()), (0, 0), "{result:?}");
        }
        result.map_err(|refusal| (refusal.stage, refusal.reason))
    };
    let mismatch = Err(("DisplayAdapter", "PackageMismatch"));
    let other_store =
        r"\SystemRoot\System32\DriverStore\FileRepository\nvrzi.inf_amd64_fedcba9876543210";
    assert_eq!(case(Some(&[ADAPTER_STORE])), Ok(MODULE));
    assert_eq!(case(Some(&[PACKAGE.to_lowercase().as_str()])), Ok(MODULE));
    assert_eq!(case(Some(&[ADAPTER_STORE, ADAPTER_STORE])), Ok(MODULE));
    // A trailing separator and the NT `\??\` form name the same package.
    for store in [
        format!(r"{ADAPTER_STORE}\"),
        format!(r"{ADAPTER_STORE}\\"),
        format!(r"\??\{PACKAGE}"),
        format!(r"\??\{PACKAGE}\"),
    ] {
        assert_eq!(case(Some(&[store.as_str()])), Ok(MODULE), "{store}");
    }
    assert_eq!(case(Some(&[r"\??\C:\"])), mismatch);
    assert_eq!(case(Some(&[r"\SystemRoot\"])), mismatch);
    // No NVIDIA adapter: the stub falls back to the ImagePath, as the gate.
    assert_eq!(case(Some(&[])), Ok(MODULE));
    assert_eq!(case(Some(&[other_store])), mismatch);
    assert_eq!(case(Some(&[OTHER_PACKAGE])), mismatch);
    assert_eq!(case(Some(&[ADAPTER_STORE, other_store])), mismatch);
    assert_eq!(
        case(Some(&[format!(r"{ADAPTER_STORE}\sub").as_str()])),
        mismatch
    );
    assert_eq!(case(Some(&[r"nvrzi.inf_amd64_0123456789abcdef"])), mismatch);
    // The package compares as managed `OrdinalIgnoreCase`: a dotless i or a
    // long s is not I or S.
    for store in [
        "\\SystemRoot\\System32\\DriverStore\\FileRepos\u{131}tory\\nvrzi.inf_amd64_0123456789abcdef",
        "\\SystemRoot\\\u{17f}ystem32\\DriverStore\\FileRepository\\nvrzi.inf_amd64_0123456789abcdef",
    ] {
        assert_eq!(case(Some(&[store])), mismatch, "{store}");
    }
    assert_eq!(case(Some(&[""])), mismatch);
    assert_eq!(case(None), Err(("DisplayAdapter", "InspectionFailed")));
}

#[test]
fn a_signer_other_than_nvidia_is_refused_and_nothing_is_loaded() {
    let fake = Fake::installed();
    for signer in [
        "CN=Microsoft Windows Hardware Compatibility Publisher, O=Microsoft Corporation, L=Redmond, S=Washington, C=US",
        "CN=Contoso, OU=1004yx4, O=NVIDIA Corporation, L=Santa Clara, S=California, C=US",
        "CN=NVIDIA Corporation, O=NVIDIA Corporation, L=Santa Clara, S=California, C=CN",
        "CN=NVIDIA Corporation, O=NVIDIA Corporation, L=Santa Clara, S=California",
        "CN=NVIDIA Corporation, O=NVIDIA Corporation, L=Santa Clara, S=California, C=US, E=a@b",
        "O=NVIDIA Corporation, CN=NVIDIA Corporation, L=Santa Clara, S=California, C=US",
        "CN=NVIDIA Corporation + OU=x, O=NVIDIA Corporation, L=Santa Clara, S=California, C=US",
        "CN=\"NVIDIA Corporation, O=NVIDIA Corporation, L=Santa Clara, S=California, C=US",
        "",
    ] {
        fake.signer(Some(signer));
        assert_eq!(
            fake.open(&Gate::new(), Instant::now()),
            Err(Refusal {
                stage: "LibraryTrust",
                reason: "PublisherMismatch",
                message: "The verified nvml.dll publisher is not NVIDIA.".into(),
            }),
            "{signer}"
        );
    }
    assert_eq!((fake.loads(), fake.live.get()), (0, 0));
    assert!(fake.memberships.borrow().is_empty());
}

#[test]
fn an_untrusted_library_or_catalog_membership_is_refused_and_nothing_is_loaded() {
    let fake = Fake::installed();
    fake.signer(None);
    let refusal = fake.open(&Gate::new(), Instant::now()).unwrap_err();
    assert_eq!(
        refusal,
        Refusal {
            stage: "LibraryTrust",
            reason: "FileUntrusted",
            message: "Windows rejected driver API file trust (0x800B0100).".into(),
        }
    );

    fake.signer(Some(NVIDIA));
    fake.member.set(false);
    assert_eq!(
        refused(fake.open(&Gate::new(), Instant::now())),
        ("CatalogMembership", "CatalogMemberUntrusted")
    );
    assert_eq!((fake.loads(), fake.live.get()), (0, 0));
}

#[test]
fn a_package_without_nvml_is_refused_without_verification() {
    let fake = Fake::installed();
    fake.set_stamp(LIBRARY, None);
    // The System32 stub alone admits nothing.
    assert_eq!(
        refused(fake.open(&Gate::new(), Instant::now())),
        ("LibraryFile", "LibraryMissing")
    );
    assert_eq!((fake.holds.get(), fake.loads()), (0, 0));
}

#[test]
fn a_module_already_mapped_from_the_path_is_reused_only_if_this_gate_admitted_it() {
    let fake = Fake::installed();
    fake.foreign.set(Some(0x7ff0));
    assert_eq!(
        refused(fake.open(&Gate::new(), Instant::now())),
        ("Load", "ModuleAlreadyLoaded")
    );
    assert_eq!(fake.loads(), 0);
    // Asked last, after the verified file was held.
    assert_eq!(*fake.touched.borrow().last().unwrap(), LIBRARY);

    fake.foreign.set(None);
    fake.mapped_fails.set(true);
    assert_eq!(
        refused(fake.open(&Gate::new(), Instant::now())),
        ("Load", "InspectionFailed")
    );
    assert_eq!(fake.loads(), 0);

    // The module this gate admitted is the one a second load finds mapped.
    fake.mapped_fails.set(false);
    let gate = Gate::new();
    assert_eq!(fake.open(&gate, Instant::now()), Ok(MODULE));
    assert_eq!(
        fake.open_for(&gate, Instant::now(), OFFSETS, true),
        Ok(MODULE)
    );
    assert_eq!(fake.loads(), 2);
    // Another gate did not admit it.
    assert_eq!(
        refused(fake.open(&Gate::new(), Instant::now())),
        ("Load", "ModuleAlreadyLoaded")
    );
    assert_eq!(fake.loads(), 2);
}

#[test]
fn a_loaded_module_other_than_the_held_file_is_freed_and_refused() {
    let fake = Fake::installed();
    *fake.module_path.borrow_mut() = STUB.into();
    assert_eq!(
        refused(fake.open(&Gate::new(), Instant::now())),
        ("Load", "LoadedModuleMismatch")
    );
    assert_eq!((fake.loads(), fake.freed.get(), fake.live.get()), (1, 1, 0));

    // The loaded path compares as managed `OrdinalIgnoreCase`: a dotless i
    // is not I.
    *fake.module_path.borrow_mut() = LIBRARY.replace("Windows", "W\u{131}ndows");
    assert_eq!(
        refused(fake.open(&Gate::new(), Instant::now())),
        ("Load", "LoadedModuleMismatch")
    );
    assert_eq!((fake.loads(), fake.freed.get(), fake.live.get()), (2, 2, 0));

    *fake.module_path.borrow_mut() = LIBRARY.into();
    fake.loadable.set(false);
    assert_eq!(
        refused(fake.open(&Gate::new(), Instant::now())),
        ("Load", "LoadFailed")
    );
    assert_eq!(fake.freed.get(), 2);
}

#[test]
fn the_display_service_must_run_from_one_driver_store_package_with_one_catalog() {
    let case = |change: &dyn Fn(&Fake)| {
        let fake = Fake::installed();
        change(&fake);
        let result = refused(fake.open(&Gate::new(), Instant::now()));
        assert_eq!((fake.holds.get(), fake.loads()), (0, 0), "{result:?}");
        result
    };
    let image = |value: &str| {
        let value = value.to_owned();
        move |fake: &Fake| fake.set("ImagePath", Registry::Text(value.clone()))
    };
    assert_eq!(
        case(&|fake| fake.registry.borrow_mut().clear()),
        ("ServiceBinding", "ServiceMissing")
    );
    assert_eq!(
        case(&|fake| fake.set("Type", Registry::Number(16))),
        ("ServiceBinding", "ServiceTypeMismatch")
    );
    assert_eq!(
        case(&|fake| fake.set("ImagePath", Registry::NoValue)),
        ("ServiceImage", "ServiceImageMissing")
    );
    assert_eq!(
        case(&image(r"System32\drivers\nvlddmkm.sys")),
        ("ServiceImage", "UnprotectedPath")
    );
    assert_eq!(
        case(&image(
            r"\SystemRoot\System32\DriverStore\FileRepository\nvrzi.inf_amd64_0123456789abcdef\other.sys"
        )),
        ("ServiceImage", "ServiceImageNameMismatch")
    );
    assert_eq!(
        case(&image(
            "\\SystemRoot\\System32\\DriverStore\\FileRepository\\nvrzi.inf_amd64_0123456789abcdef\\nvlddmkm.\u{17f}y\u{17f}"
        )),
        ("ServiceImage", "ServiceImageNameMismatch")
    );
    assert_eq!(
        case(&image(
            r"\SystemRoot\System32\DriverStore\FileRepository\nvlddmkm.sys"
        )),
        ("ServiceImage", "ServiceImageOutsidePackage")
    );
    assert_eq!(
        case(&image(
            r"\SystemRoot\System32\DriverStore\FileRepository\a\b\nvlddmkm.sys"
        )),
        ("ServiceImage", "ServiceImageOutsidePackage")
    );
    assert_eq!(
        case(&image(
            r"\SystemRoot\System32\DriverStore\FileRepository\a\..\..\..\nvlddmkm.sys"
        )),
        ("ServiceImage", "UnprotectedPath")
    );
    assert_eq!(
        case(&|fake| fake.set_stamp(&self::image(), None)),
        ("ServiceImage", "ServiceImageNotFound")
    );
    assert_eq!(
        case(&|fake| fake.catalogs.borrow_mut().clear()),
        ("Catalog", "CatalogMissingOrAmbiguous")
    );
    assert_eq!(
        case(&|fake| fake.catalogs.borrow_mut().push("nv_other.cat".into())),
        ("Catalog", "CatalogMissingOrAmbiguous")
    );
    for name in [r"a\b.cat", "a/b.cat", r"..\NV_DISP.CAT", "NV_DISP.CAT.txt"] {
        assert_eq!(
            case(&|fake| *fake.catalogs.borrow_mut() = vec![name.into()]),
            ("Catalog", "InvalidPackageFileName"),
            "{name}"
        );
    }
}

#[test]
fn an_unchanged_refusal_is_reused_until_a_file_changes_or_its_lifetime_ends() {
    let (fake, gate, start) = (Fake::installed(), Gate::new(), Instant::now());
    fake.signer(None);
    let first = fake.open(&gate, start);
    assert_eq!(fake.open(&gate, start + Duration::from_secs(1)), first);
    // Another caller is answered by an admission refusal too.
    assert_eq!(
        fake.open_for(&gate, start + Duration::from_secs(1), OFFSETS, true),
        first
    );
    assert_eq!(fake.holds.get(), 1);

    // A replaced library or service image is verified again at once.
    fake.set_stamp(LIBRARY, Some(stamp(2)));
    assert_eq!(fake.open(&gate, start + Duration::from_secs(2)), first);
    assert_eq!(fake.holds.get(), 2);
    fake.set_stamp(&image(), Some(stamp(2)));
    assert_eq!(fake.open(&gate, start + Duration::from_secs(3)), first);
    assert_eq!(fake.holds.get(), 3);
    // So is another package whose files carry the same stamps.
    let other = r"\SystemRoot\System32\DriverStore\FileRepository\nvrzi.inf_amd64_fedcba9876543210\nvlddmkm.sys";
    fake.set("ImagePath", Registry::Text(other.into()));
    fake.set_stamp(&format!(r"{OTHER_PACKAGE}\nvlddmkm.sys"), Some(stamp(2)));
    fake.set_stamp(&format!(r"{OTHER_PACKAGE}\nvml.dll"), Some(stamp(2)));
    fake.adapters(Some(&[OTHER_PACKAGE]));
    assert_eq!(fake.open(&gate, start + Duration::from_secs(3)), first);
    assert_eq!(fake.holds.get(), 4);
    fake.set("ImagePath", Registry::Text(IMAGE_VALUE.into()));
    fake.adapters(Some(&[ADAPTER_STORE]));
    assert_eq!(fake.open(&gate, start + Duration::from_secs(3)), first);
    assert_eq!(fake.holds.get(), 5);

    // An unchanged one once its lifetime has passed.
    let later = start + Duration::from_secs(3) + REFUSAL_LIFETIME;
    assert_eq!(fake.open(&gate, later - Duration::from_millis(1)), first);
    assert_eq!(fake.holds.get(), 5);
    fake.signer(Some(NVIDIA));
    assert_eq!(fake.open(&gate, later), Ok(MODULE));
    assert_eq!(fake.holds.get(), 6);

    // An admitted load is not reused: the next load is verified again.
    assert_eq!(fake.open(&gate, later), Ok(MODULE));
    assert_eq!(fake.holds.get(), 7);
    assert_eq!(fake.loads(), 2);
}

/// A refusal is keyed by the service image as the gate compares paths,
/// managed `OrdinalIgnoreCase`: a case variant reuses it, and a spelling
/// the recorded table keeps apart (ß against SS) is verified again. The
/// fake file system joins ß and SS, so only the key tells them apart.
#[test]
fn the_refusal_key_spells_the_image_as_managed_ordinal_ignore_case() {
    let (fake, gate, now) = (Fake::installed(), Gate::new(), Instant::now());
    fake.signer(None);
    let first = fake.open(&gate, now);
    assert_eq!(fake.holds.get(), 1);
    let variant = r"\SYSTEMROOT\system32\DRIVERSTORE\filerepository\NVRZI.INF_AMD64_0123456789ABCDEF\NVLDDMKM.SYS";
    fake.set("ImagePath", Registry::Text(variant.into()));
    assert_eq!(fake.open(&gate, now), first);
    assert_eq!(fake.holds.get(), 1);

    // No adapter: the stub falls back to the ImagePath's package.
    fake.adapters(Some(&[]));
    let package = |name: &str| format!(r"C:\Windows\System32\DriverStore\FileRepository\{name}");
    fake.set_stamp(
        &format!(r"{}\nvlddmkm.sys", package("stra\u{df}e")),
        Some(stamp(1)),
    );
    fake.set_stamp(
        &format!(r"{}\nvml.dll", package("stra\u{df}e")),
        Some(stamp(1)),
    );
    for (name, holds) in [("stra\u{df}e", 2), ("STRA\u{df}E", 2), ("STRASSE", 3)] {
        let image = format!(r"\SystemRoot\System32\DriverStore\FileRepository\{name}\nvlddmkm.sys");
        fake.set("ImagePath", Registry::Text(image));
        assert_eq!(fake.open(&gate, now), first, "{name}");
        assert_eq!(fake.holds.get(), holds, "{name}");
    }
}

#[test]
fn a_refusal_is_recorded_once_with_its_stage_and_reason_until_it_changes() {
    let (fake, gate, now) = (Fake::installed(), Gate::new(), Instant::now());
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    fake.signer(Some("CN=Contoso"));
    // A refusal before the sink is composed is recorded once it is.
    let _ = fake.open(&gate, now);
    gate.record_into(Box::new(move |category, message| {
        sink.lock().unwrap().push(format!("{category}: {message}"));
    }));
    let _ = fake.open(&gate, now);
    let _ = fake.open(&gate, now + REFUSAL_LIFETIME);
    fake.signer(None);
    let _ = fake.open(&gate, now + REFUSAL_LIFETIME * 2);
    fake.signer(Some(NVIDIA));
    assert!(fake.open(&gate, now + REFUSAL_LIFETIME * 3).is_ok());
    fake.signer(None);
    let _ = fake.open(&gate, now + REFUSAL_LIFETIME * 4);
    fake.signer(Some(NVIDIA));
    let _ = fake.open_for(&gate, now + REFUSAL_LIFETIME * 5, OFFSETS, false);
    let untrusted = "OpenBlade.DiagnosticTrace: NVIDIA NVML (nvml.dll) was refused at LibraryTrust (FileUntrusted): Windows rejected driver API file trust (0x800B0100).";
    assert_eq!(
        *lines.lock().unwrap(),
        [
            "OpenBlade.DiagnosticTrace: NVIDIA NVML (nvml.dll) was refused at LibraryTrust (PublisherMismatch): The verified nvml.dll publisher is not NVIDIA.",
            untrusted,
            untrusted,
            "OpenBlade.DiagnosticTrace: NVIDIA NVML (nvml.dll) was refused at Resolve (ExportMissing): nvml.dll lacks a function the GPU clock-offset backend needs.",
        ]
    );
}

#[test]
fn a_refused_library_is_never_resolved_and_an_unresolved_one_is_freed() {
    let (fake, gate) = (Fake::installed(), Gate::new());
    fake.signer(None);
    let resolved = Cell::new(0);
    let resolve = |module: &u32| {
        resolved.set(resolved.get() + 1);
        Some(*module)
    };
    // The callers map a refusal to NVML_ERROR_LIBRARY_NOT_FOUND, which
    // leaves the temperature null and the clock offsets unavailable
    // (`gpu-clock-offset-vectors.json` pins an init of status 12).
    assert!(
        gate.open(&fake, Instant::now(), TEMPERATURE, resolve)
            .is_err()
    );
    assert_eq!((resolved.get(), fake.loads()), (0, 0));

    fake.signer(Some(NVIDIA));
    assert_eq!(
        Gate::new().open(&fake, Instant::now(), TEMPERATURE, resolve),
        Ok(MODULE)
    );
    assert_eq!((resolved.get(), fake.freed.get()), (1, 0));
}

#[test]
fn a_library_that_lacks_a_function_is_freed_and_not_verified_again_for_that_caller() {
    let (fake, gate, start) = (Fake::installed(), Gate::new(), Instant::now());
    assert_eq!(
        fake.open_for(&gate, start, OFFSETS, false),
        Err(Refusal {
            stage: "Resolve",
            reason: "ExportMissing",
            message: "nvml.dll lacks a function the GPU clock-offset backend needs.".into(),
        })
    );
    assert_eq!(
        (fake.loads(), fake.freed.get(), fake.references.get()),
        (1, 1, 0)
    );
    // Each later attempt is answered without a verification or a load.
    for second in 1..4 {
        assert_eq!(
            refused(fake.open_for(&gate, start + Duration::from_secs(second), OFFSETS, false)),
            ("Resolve", "ExportMissing")
        );
    }
    assert_eq!((fake.holds.get(), fake.loads()), (1, 1));

    // Another caller whose functions are present is still admitted, and
    // does not clear the first caller's refusal.
    assert_eq!(
        fake.open_for(&gate, start + Duration::from_secs(4), TEMPERATURE, true),
        Ok(MODULE)
    );
    assert_eq!(
        refused(fake.open_for(&gate, start + Duration::from_secs(5), OFFSETS, true)),
        ("Resolve", "ExportMissing")
    );
    assert_eq!((fake.holds.get(), fake.loads()), (2, 2));

    // A replaced library, or the refusal's lifetime, verifies it again.
    fake.set_stamp(LIBRARY, Some(stamp(2)));
    assert!(
        fake.open_for(&gate, start + Duration::from_secs(6), OFFSETS, false)
            .is_err()
    );
    assert_eq!(fake.holds.get(), 3);
    assert_eq!(
        fake.open_for(
            &gate,
            start + Duration::from_secs(6) + REFUSAL_LIFETIME,
            OFFSETS,
            true
        ),
        Ok(MODULE)
    );
    assert_eq!(fake.holds.get(), 4);
}

#[test]
fn a_module_left_mapped_after_a_failed_resolution_is_still_the_gates_own() {
    let (fake, gate, now) = (Fake::installed(), Gate::new(), Instant::now());
    fake.pinned.set(true);
    assert_eq!(
        refused(fake.open_for(&gate, now, OFFSETS, false)),
        ("Resolve", "ExportMissing")
    );
    assert_eq!((fake.freed.get(), fake.references.get()), (1, 1));
    // The pinned module is the file this gate verified and mapped, so the
    // next caller reuses it instead of refusing it as unverified.
    assert_eq!(fake.open_for(&gate, now, TEMPERATURE, true), Ok(MODULE));
    assert_eq!(fake.loads(), 2);
    // A module a free released is not remembered.
    let (fake, gate) = (Fake::installed(), Gate::new());
    assert!(fake.open_for(&gate, now, OFFSETS, false).is_err());
    fake.foreign.set(Some(MODULE as usize));
    assert_eq!(
        refused(fake.open_for(&gate, now, TEMPERATURE, true)),
        ("Load", "ModuleAlreadyLoaded")
    );
}
