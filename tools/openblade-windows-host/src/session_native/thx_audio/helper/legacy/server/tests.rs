//! The COM registration and service checks over a scripted registry and
//! service manager: the pinned registration passes, and each redirection,
//! override, other server or changed service fails closed.
use super::*;
use std::collections::BTreeMap;

pub(crate) const SYSTEM: &str = r"C:\Windows\System32";
pub(crate) const SERVER_PATH: &str = r"C:\Windows\System32\VSSrv.exe";

/// HKLM values by `(key, name)`, upper-cased keys standing for the
/// registry's case-insensitive lookup, and the HKCU keys that exist.
#[derive(Clone, Default)]
pub(crate) struct Scripted {
    machine: BTreeMap<String, BTreeMap<String, Registry>>,
    pub(crate) user: Vec<String>,
    status: Option<ServiceStatus>,
    pub(crate) image: Option<String>,
}

impl Scripted {
    fn set(&mut self, key: &str, name: &str, value: Registry) {
        self.machine
            .entry(key.to_uppercase())
            .or_default()
            .insert(name.to_uppercase(), value);
    }

    fn text(&mut self, key: &str, name: &str, value: &str) {
        self.set(key, name, Registry::Text(value.into()));
    }

    fn key(&mut self, key: &str) {
        self.machine.entry(key.to_uppercase()).or_default();
    }
}

impl ComRegistry for Scripted {
    fn user_key_exists(&self, path: &str) -> Result<bool, &'static str> {
        Ok(self.user.iter().any(|key| key.eq_ignore_ascii_case(path)))
    }

    fn machine(&self, path: &str, name: &str) -> Result<Registry, &'static str> {
        Ok(match self.machine.get(&path.to_uppercase()) {
            None => Registry::NoKey,
            Some(values) => values
                .get(&name.to_uppercase())
                .cloned()
                .unwrap_or(Registry::NoValue),
        })
    }
}

impl Services for Scripted {
    fn status(&self) -> Result<ServiceStatus, &'static str> {
        self.status.ok_or(INVALID_OPERATION)
    }

    fn process_image(&self, _: u32) -> Option<String> {
        self.image.clone()
    }
}

/// VSSrv 2.6.5.0's registration as its installer writes it, and its
/// running service.
pub(crate) fn pinned() -> Scripted {
    let mut registry = Scripted::default();
    for class in [SETTINGS_CLASS, THX_CLASS] {
        let path = format!(r"Software\Classes\CLSID\{class}");
        registry.text(&path, "AppID", APP_ID);
        registry.text(&format!(r"{path}\TypeLib"), "", TYPE_LIBRARY);
        registry.text(&format!(r"{path}\LocalServer32"), "", SERVER_PATH);
    }
    let app = format!(r"Software\Classes\AppID\{APP_ID}");
    registry.text(&app, "LocalService", "VSSrv");
    for interface in [SETTINGS_INTERFACE, THX_INTERFACE] {
        let path = format!(r"Software\Classes\Interface\{interface}");
        registry.text(
            &format!(r"{path}\ProxyStubClsid32"),
            "",
            UNIVERSAL_MARSHALER,
        );
        registry.text(&format!(r"{path}\TypeLib"), "", TYPE_LIBRARY);
        registry.text(&format!(r"{path}\TypeLib"), "Version", "1.0");
    }
    registry.text(
        &format!(r"Software\Classes\CLSID\{UNIVERSAL_MARSHALER}\InprocServer32"),
        "",
        r"C:\Windows\System32\oleaut32.dll",
    );
    registry.text(
        &format!(r"Software\Classes\TypeLib\{TYPE_LIBRARY}\1.0\0\win64"),
        "",
        &format!("\"{SERVER_PATH}\""),
    );
    registry.text(
        r"SYSTEM\CurrentControlSet\Services\VSSrv",
        "ImagePath",
        SERVER_PATH,
    );
    registry.status = Some(ServiceStatus {
        state: RUNNING,
        kind: OWN_PROCESS,
        process_id: 4242,
    });
    registry.image = Some(r"c:\windows\system32\vssrv.exe".into());
    registry
}

#[test]
fn the_pinned_registration_and_running_service_pass() {
    let registry = pinned();
    assert_eq!(verify_registration(&registry, SYSTEM), Ok(()));
    assert_eq!(running_service(&registry, &registry, SERVER_PATH), Ok(4242));
}

#[test]
fn a_per_user_override_of_any_registration_fails_closed() {
    for path in [
        format!(r"AppID\{APP_ID}"),
        r"AppID\VSSrv.exe".to_owned(),
        format!(r"TypeLib\{TYPE_LIBRARY}"),
        format!(r"CLSID\{SETTINGS_CLASS}"),
        format!(r"CLSID\{THX_CLASS}"),
        format!(r"CLSID\{UNIVERSAL_MARSHALER}"),
        format!(r"Interface\{SETTINGS_INTERFACE}"),
        format!(r"Interface\{THX_INTERFACE}"),
    ] {
        let mut registry = pinned();
        registry.user.push(format!(r"software\classes\{path}"));
        assert_eq!(
            verify_registration(&registry, SYSTEM),
            Err("InvalidDataException"),
            "{path}"
        );
    }
}

/// One change to the pinned registration.
type Mutation<'a> = Box<dyn Fn(&mut Scripted) + 'a>;

#[test]
fn a_misregistered_class_fails_closed() {
    let settings = format!(r"Software\Classes\CLSID\{SETTINGS_CLASS}");
    let thx = format!(r"Software\Classes\CLSID\{THX_CLASS}");
    let app = format!(r"Software\Classes\AppID\{APP_ID}");
    let interface = format!(r"Software\Classes\Interface\{THX_INTERFACE}");
    let settings_interface = format!(r"Software\Classes\Interface\{SETTINGS_INTERFACE}");
    let marshaler = format!(r"Software\Classes\CLSID\{UNIVERSAL_MARSHALER}");
    let mutations: Vec<(&str, Mutation<'_>)> = vec![
        (
            "an unregistered class",
            Box::new(|registry| {
                registry.machine.remove(&thx.to_uppercase());
            }),
        ),
        (
            "another AppID",
            Box::new(|registry| {
                registry.text(&settings, "AppID", "{00000000-0000-0000-0000-000000000000}")
            }),
        ),
        (
            "a numeric AppID",
            Box::new(|registry| registry.set(&settings, "AppID", Registry::Number(1))),
        ),
        (
            "another type library",
            Box::new(|registry| {
                registry.text(
                    &format!(r"{thx}\TypeLib"),
                    "",
                    "{00000000-0000-0000-0000-000000000000}",
                )
            }),
        ),
        (
            "another local server",
            Box::new(|registry| {
                registry.text(&format!(r"{thx}\LocalServer32"), "", r"C:\Temp\VSSrv.exe")
            }),
        ),
        (
            "server arguments",
            Box::new(|registry| {
                registry.text(
                    &format!(r"{thx}\LocalServer32"),
                    "",
                    &format!("{SERVER_PATH} -Embedding"),
                )
            }),
        ),
        (
            "an unexpanded server",
            Box::new(|registry| {
                registry.text(
                    &format!(r"{thx}\LocalServer32"),
                    "",
                    r"%SystemRoot%\System32\VSSrv.exe",
                )
            }),
        ),
        (
            "an in-process server",
            Box::new(|registry| registry.key(&format!(r"{settings}\InprocServer32"))),
        ),
        (
            "an in-process handler",
            Box::new(|registry| registry.key(&format!(r"{thx}\InprocHandler32"))),
        ),
        (
            "TreatAs",
            Box::new(|registry| registry.key(&format!(r"{thx}\TreatAs"))),
        ),
        (
            "AutoTreatAs",
            Box::new(|registry| registry.key(&format!(r"{settings}\AutoTreatAs"))),
        ),
        (
            "another service",
            Box::new(|registry| registry.text(&app, "LocalService", "Other")),
        ),
        (
            "a surrogate",
            Box::new(|registry| registry.text(&app, "DllSurrogate", "")),
        ),
        (
            "a remote server",
            Box::new(|registry| registry.text(&app, "RemoteServerName", "host")),
        ),
        (
            "RunAs",
            Box::new(|registry| registry.set(&app, "RunAs", Registry::Other)),
        ),
        (
            "service parameters",
            Box::new(|registry| registry.set(&app, "ServiceParameters", Registry::Number(0))),
        ),
        (
            "another proxy",
            Box::new(|registry| {
                registry.text(
                    &format!(r"{interface}\ProxyStubClsid32"),
                    "",
                    "{00020420-0000-0000-C000-000000000046}",
                )
            }),
        ),
        (
            "another settings interface proxy",
            Box::new(|registry| {
                registry.text(
                    &format!(r"{settings_interface}\ProxyStubClsid32"),
                    "",
                    "{00020420-0000-0000-C000-000000000046}",
                )
            }),
        ),
        (
            "an unregistered settings interface",
            Box::new(|registry| {
                registry
                    .machine
                    .retain(|key, _| !key.starts_with(&settings_interface.to_uppercase()));
            }),
        ),
        (
            "another interface type library",
            Box::new(|registry| {
                registry.text(
                    &format!(r"{interface}\TypeLib"),
                    "",
                    "{00000000-0000-0000-0000-000000000000}",
                )
            }),
        ),
        (
            "another type library version",
            Box::new(|registry| registry.text(&format!(r"{interface}\TypeLib"), "Version", "2.0")),
        ),
        (
            "another marshaler",
            Box::new(|registry| {
                registry.text(
                    &format!(r"{marshaler}\InprocServer32"),
                    "",
                    r"C:\Temp\oleaut32.dll",
                )
            }),
        ),
        (
            "a redirected marshaler",
            Box::new(|registry| registry.key(&format!(r"{marshaler}\TreatAs"))),
        ),
        (
            "an auto-redirected marshaler",
            Box::new(|registry| registry.key(&format!(r"{marshaler}\AutoTreatAs"))),
        ),
        // Full case mapping is not .NET OrdinalIgnoreCase: sharp s is not SS.
        (
            "a service name in another script",
            Box::new(|registry| registry.text(&app, "LocalService", "V\u{df}rv")),
        ),
        (
            "a server path in another script",
            Box::new(|registry| {
                registry.text(
                    &format!(r"{thx}\LocalServer32"),
                    "",
                    "C:\\Windows\\Sy\u{fb06}em32\\VSSrv.exe",
                )
            }),
        ),
        // Nor is a long s or a dotless i its ASCII upper case, even where
        // dropping a character keeps the UTF-8 length.
        (
            "a service name with long s",
            Box::new(|registry| registry.text(&app, "LocalService", "V\u{17f}\u{17f}")),
        ),
        (
            "a server path with dotless i and long s",
            Box::new(|registry| {
                registry.text(
                    &format!(r"{thx}\LocalServer32"),
                    "",
                    "C:\\W\u{131}ndow\u{17f}\\\u{17f}y\u{17f}tem32\\V\u{17f}\u{17f}",
                )
            }),
        ),
        (
            "another type library file",
            Box::new(|registry| {
                registry.text(
                    &format!(r"Software\Classes\TypeLib\{TYPE_LIBRARY}\1.0\0\win64"),
                    "",
                    &format!("{SERVER_PATH},1"),
                )
            }),
        ),
    ];
    for (name, mutation) in mutations {
        let mut registry = pinned();
        mutation(&mut registry);
        assert_eq!(
            verify_registration(&registry, SYSTEM),
            Err("InvalidDataException"),
            "{name}"
        );
    }
}

#[test]
fn only_the_pinned_running_own_process_service_passes() {
    for (name, status, error) in [
        ("not queried", None, INVALID_OPERATION),
        (
            "stopped",
            Some(ServiceStatus {
                state: 1,
                kind: OWN_PROCESS,
                process_id: 4242,
            }),
            INVALID_OPERATION,
        ),
        (
            "shared",
            Some(ServiceStatus {
                state: RUNNING,
                kind: 0x20,
                process_id: 4242,
            }),
            INVALID_OPERATION,
        ),
        (
            "interactive",
            Some(ServiceStatus {
                state: RUNNING,
                kind: 0x110,
                process_id: 4242,
            }),
            INVALID_OPERATION,
        ),
        (
            "no process",
            Some(ServiceStatus {
                state: RUNNING,
                kind: OWN_PROCESS,
                process_id: 0,
            }),
            INVALID_OPERATION,
        ),
    ] {
        let mut registry = pinned();
        registry.status = status;
        assert_eq!(
            running_service(&registry, &registry, SERVER_PATH),
            Err(error),
            "{name}"
        );
    }
    let mut registry = pinned();
    registry.image = None;
    assert_eq!(
        running_service(&registry, &registry, SERVER_PATH),
        Err("InvalidDataException")
    );
    for image in [
        r"C:\Temp\VSSrv.exe",
        "c:\\w\u{131}ndows\\system32\\vssrv.ex",
    ] {
        registry.image = Some(image.into());
        assert_eq!(
            running_service(&registry, &registry, SERVER_PATH),
            Err("InvalidDataException"),
            "{image}"
        );
    }
    let mut registry = pinned();
    registry.text(
        r"SYSTEM\CurrentControlSet\Services\VSSrv",
        "ImagePath",
        &format!("{SERVER_PATH} -k"),
    );
    assert_eq!(
        running_service(&registry, &registry, SERVER_PATH),
        Err("InvalidDataException")
    );
}

#[test]
fn the_registration_ids_are_managed_s() {
    const VECTORS: &str =
        include_str!("../../../../../../tests/data/thx-helper-legacy-vectors.json");
    let vectors: serde_json::Value = serde_json::from_str(VECTORS).unwrap();
    let adapter = &vectors["adapter"];
    for (name, native) in [
        ("settingsClass", SETTINGS_CLASS),
        ("thxClass", THX_CLASS),
        ("settingsInterface", SETTINGS_INTERFACE),
        ("thxInterface", THX_INTERFACE),
        ("appId", APP_ID),
        ("typeLibrary", TYPE_LIBRARY),
        ("universalMarshaler", UNIVERSAL_MARSHALER),
    ] {
        assert_eq!(adapter[name], native, "{name}");
    }
}

#[test]
fn reviewed_guids_parse_to_their_canonical_value() {
    assert_eq!(guid(SETTINGS_CLASS), 0x087E4DB6_0519_4A63_9099_9201915E1371);
    assert_eq!(guid(THX_INTERFACE), 0x3B3AF690_70A6_4DDA_BBEA_0B96493E9DA3);
}
