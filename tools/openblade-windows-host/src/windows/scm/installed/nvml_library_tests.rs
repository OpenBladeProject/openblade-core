//! The NVML gate's decisions over a scripted `Machine`: which nvml.dll it
//! admits, why it refuses one, that a refusal never loads the library, that
//! the verified file stays held until it is mapped, and when a refusal is
//! verified again. No test loads nvml.dll or calls WinVerifyTrust.

use super::{Gate, Machine, REFUSAL_LIFETIME, Refusal, Stamp, load_through};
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
const LIBRARY: &str = r"C:\Windows\System32\nvml.dll";
const SERVICE: &str = r"SYSTEM\CurrentControlSet\Services\nvlddmkm";
const PACKAGE: &str =
    r"C:\Windows\System32\DriverStore\FileRepository\nvrzi.inf_amd64_0123456789abcdef";
const IMAGE_VALUE: &str = r"\SystemRoot\System32\DriverStore\FileRepository\nvrzi.inf_amd64_0123456789abcdef\nvlddmkm.sys";
/// The subject this host's NVIDIA driver 621.24 nvml.dll is signed with.
const NVIDIA: &str =
    "CN=NVIDIA Corporation, OU=1004yx4, O=NVIDIA Corporation, L=Santa Clara, S=California, C=US";
const MODULE: u32 = 0x4e56;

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

/// An installed NVIDIA DCH display driver with a trusted, NVIDIA-signed
/// System32 nvml.dll in its package catalog, as scripted state, and the
/// calls the gate made.
struct Fake {
    registry: RefCell<HashMap<String, Registry>>,
    stamps: RefCell<HashMap<String, Stamp>>,
    catalogs: RefCell<Vec<String>>,
    /// The verified signer, or None for a file Windows does not trust.
    signer: RefCell<Option<String>>,
    member: Cell<bool>,
    loadable: Cell<bool>,
    /// What `GetModuleFileNameW` reports for the loaded module.
    module_path: RefCell<String>,
    live: Rc<Cell<usize>>,
    holds: Cell<usize>,
    memberships: RefCell<Vec<(String, String)>>,
    /// Each load's path and how many holds were live at it.
    loads: RefCell<Vec<(String, usize)>>,
    freed: Cell<usize>,
}

impl Fake {
    fn installed() -> Self {
        let fake = Self {
            registry: RefCell::default(),
            stamps: RefCell::default(),
            catalogs: RefCell::new(vec!["NV_DISP.CAT".into()]),
            signer: RefCell::new(Some(NVIDIA.into())),
            member: Cell::new(true),
            loadable: Cell::new(true),
            module_path: RefCell::new(r"C:\WINDOWS\system32\nvml.dll".into()),
            live: Rc::default(),
            holds: Cell::new(0),
            memberships: RefCell::default(),
            loads: RefCell::default(),
            freed: Cell::new(0),
        };
        fake.set("Type", Registry::Number(1));
        fake.set("ImagePath", Registry::Text(IMAGE_VALUE.into()));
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

    fn open(&self, gate: &Gate, now: Instant) -> Result<u32, Refusal> {
        gate.open(self, now)
    }

    fn loads(&self) -> usize {
        self.loads.borrow().len()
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

    fn stamp(&self, path: &str) -> io::Result<Option<Stamp>> {
        Ok(self.stamps.borrow().get(&path.to_uppercase()).copied())
    }

    fn catalogs(&self, directory: &str) -> io::Result<Vec<String>> {
        assert_eq!(directory, PACKAGE);
        Ok(self.catalogs.borrow().clone())
    }

    fn hold(&self, path: &str, publisher: &dyn Fn(&str) -> bool) -> Result<Hold, Reject> {
        assert_eq!(path, LIBRARY);
        self.holds.set(self.holds.get() + 1);
        if self.stamp(path).unwrap().is_none() {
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
        if !publisher(&signer) {
            return Err(reject(
                "PublisherMismatch",
                "The verified driver API file publisher is not allowed.",
            ));
        }
        self.live.set(self.live.get() + 1);
        Ok(Hold(self.live.clone()))
    }

    fn verify_catalog(&self, catalog: &str, member: &str) -> io::Result<()> {
        self.memberships
            .borrow_mut()
            .push((catalog.into(), member.into()));
        if self.member.get() {
            Ok(())
        } else {
            Err(io::Error::other(
                "Windows rejected driver catalog member trust (0x800B0100).",
            ))
        }
    }

    fn load(&self, path: &str) -> io::Result<u32> {
        self.loads.borrow_mut().push((path.into(), self.live.get()));
        if self.loadable.get() {
            Ok(MODULE)
        } else {
            Err(io::Error::other("The specified module could not be found."))
        }
    }

    fn module_path(&self, library: &u32) -> io::Result<String> {
        assert_eq!(*library, MODULE);
        Ok(self.module_path.borrow().clone())
    }

    fn free(&self, library: u32) {
        assert_eq!(library, MODULE);
        self.freed.set(self.freed.get() + 1);
    }
}

fn refused(result: Result<u32, Refusal>) -> (&'static str, &'static str) {
    let refusal = result.expect_err("the gate refuses");
    (refusal.stage, refusal.reason)
}

#[test]
fn a_trusted_nvidia_library_in_the_display_package_catalog_is_loaded_while_held() {
    let fake = Fake::installed();
    assert_eq!(fake.open(&Gate::new(), Instant::now()), Ok(MODULE));
    // Mapped by its full path while the verified file was still held.
    assert_eq!(*fake.loads.borrow(), [(LIBRARY.to_owned(), 1)]);
    assert_eq!(
        *fake.memberships.borrow(),
        [(format!(r"{PACKAGE}\NV_DISP.CAT"), LIBRARY.to_owned())]
    );
    assert_eq!((fake.live.get(), fake.freed.get()), (0, 0));

    // A renewed certificate that changes or drops the organizational unit
    // is the same publisher.
    for signer in [
        "CN=NVIDIA Corporation, O=NVIDIA Corporation, L=Santa Clara, S=California, C=US",
        "CN=NVIDIA Corporation, OU=2-J, O=NVIDIA Corporation, L=Santa Clara, S=California, C=US",
    ] {
        fake.signer(Some(signer));
        assert_eq!(
            fake.open(&Gate::new(), Instant::now()),
            Ok(MODULE),
            "{signer}"
        );
    }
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
            refused(fake.open(&Gate::new(), Instant::now())),
            ("LibraryTrust", "PublisherMismatch"),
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
fn a_missing_library_is_refused_without_verification() {
    let fake = Fake::installed();
    fake.set_stamp(LIBRARY, None);
    assert_eq!(
        refused(fake.open(&Gate::new(), Instant::now())),
        ("LibraryFile", "LibraryMissing")
    );
    assert_eq!((fake.holds.get(), fake.loads()), (0, 0));
}

#[test]
fn a_loaded_module_other_than_the_held_file_is_freed_and_refused() {
    let fake = Fake::installed();
    *fake.module_path.borrow_mut() = r"C:\Users\Public\nvml.dll".into();
    assert_eq!(
        refused(fake.open(&Gate::new(), Instant::now())),
        ("Load", "LoadedModuleMismatch")
    );
    assert_eq!((fake.loads(), fake.freed.get(), fake.live.get()), (1, 1, 0));

    *fake.module_path.borrow_mut() = LIBRARY.into();
    fake.loadable.set(false);
    assert_eq!(
        refused(fake.open(&Gate::new(), Instant::now())),
        ("Load", "LoadFailed")
    );
    assert_eq!(fake.freed.get(), 1);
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
}

#[test]
fn an_unchanged_refusal_is_reused_until_a_file_changes_or_its_lifetime_ends() {
    let (fake, gate, start) = (Fake::installed(), Gate::new(), Instant::now());
    fake.signer(None);
    let first = fake.open(&gate, start);
    assert_eq!(fake.open(&gate, start + Duration::from_secs(1)), first);
    assert_eq!(fake.holds.get(), 1);

    // A replaced library or service image is verified again at once.
    fake.set_stamp(LIBRARY, Some(stamp(2)));
    assert_eq!(fake.open(&gate, start + Duration::from_secs(2)), first);
    assert_eq!(fake.holds.get(), 2);
    fake.set_stamp(&image(), Some(stamp(2)));
    assert_eq!(fake.open(&gate, start + Duration::from_secs(3)), first);
    assert_eq!(fake.holds.get(), 3);

    // An unchanged one once its lifetime has passed.
    let later = start + Duration::from_secs(3) + REFUSAL_LIFETIME;
    assert_eq!(fake.open(&gate, later - Duration::from_millis(1)), first);
    assert_eq!(fake.holds.get(), 3);
    fake.signer(Some(NVIDIA));
    assert_eq!(fake.open(&gate, later), Ok(MODULE));
    assert_eq!(fake.holds.get(), 4);

    // An admitted load is not reused: the next load is verified again.
    assert_eq!(fake.open(&gate, later), Ok(MODULE));
    assert_eq!(fake.holds.get(), 5);
    assert_eq!(fake.loads(), 2);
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
    let untrusted = "OpenBlade.DiagnosticTrace: NVIDIA NVML (nvml.dll) was refused at LibraryTrust (FileUntrusted): Windows rejected driver API file trust (0x800B0100).";
    assert_eq!(
        *lines.lock().unwrap(),
        [
            "OpenBlade.DiagnosticTrace: NVIDIA NVML (nvml.dll) was refused at LibraryTrust (PublisherMismatch): The verified driver API file publisher is not allowed.",
            untrusted,
            untrusted,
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
    // The callers map None to NVML_ERROR_LIBRARY_NOT_FOUND, which leaves the
    // temperature null and the clock offsets unavailable
    // (`gpu-clock-offset-vectors.json` pins an init of status 12).
    assert_eq!(load_through(&gate, &fake, Instant::now(), resolve), None);
    assert_eq!((resolved.get(), fake.loads()), (0, 0));

    fake.signer(Some(NVIDIA));
    assert_eq!(
        load_through(&Gate::new(), &fake, Instant::now(), resolve),
        Some(MODULE)
    );
    assert_eq!((resolved.get(), fake.freed.get()), (1, 0));
    assert_eq!(
        load_through(&Gate::new(), &fake, Instant::now(), |_| None::<()>),
        None
    );
    assert_eq!(fake.freed.get(), 1);
}
