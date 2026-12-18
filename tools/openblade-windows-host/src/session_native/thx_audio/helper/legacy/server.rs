//! Managed `LegacyThxAudioNativeAdapter.CheckRegistration` and
//! `RequireRunningService`: the pinned COM registration of the VSSrv local
//! server and its running service, checked before and after each
//! activation. Values are compared unexpanded and without case; any
//! redirection, per-user override, activation override or other server
//! fails closed. Text compares as .NET `OrdinalIgnoreCase` does, through
//! managed's recorded case table: one character to one, so neither a full
//! case mapping (sharp s to `SS`) nor a dotless i or long s for its ASCII
//! upper case matches.
use super::super::super::admission::eq_ci;
use crate::driver_trust::{package::Registry, paths};

/// `VSSrv` 2.6.5.0's settings and THX classes and interfaces, its AppID and
/// type library, and the universal marshaler its interfaces use.
pub(crate) const SETTINGS_CLASS: &str = "{087E4DB6-0519-4A63-9099-9201915E1371}";
pub(crate) const THX_CLASS: &str = "{2CCFC059-A1C5-4408-BCE5-0B23690DA7A2}";
pub(crate) const SETTINGS_INTERFACE: &str = "{392375FF-8204-4A26-B4C5-AF4B71ACA729}";
pub(crate) const THX_INTERFACE: &str = "{3B3AF690-70A6-4DDA-BBEA-0B96493E9DA3}";
const APP_ID: &str = "{EF809770-D328-4410-9772-32775E710711}";
const TYPE_LIBRARY: &str = "{1FD49704-F52F-4A60-80C6-E22723DEEBE2}";
const UNIVERSAL_MARSHALER: &str = "{00020424-0000-0000-C000-000000000046}";
pub(crate) const SERVICE: &str = "VSSrv";
pub(crate) const SERVER: &str = "VSSrv.exe";
/// `SERVICE_RUNNING`.
const RUNNING: u32 = 4;
/// `SERVICE_WIN32_OWN_PROCESS`.
const OWN_PROCESS: u32 = 0x10;

const INVALID_DATA: &str = "InvalidDataException";
pub(crate) const INVALID_OPERATION: &str = "InvalidOperationException";

/// The registry the checks read: HKCU and HKLM, both 64-bit views.
pub(crate) trait ComRegistry {
    /// Whether `HKCU\<path>` exists.
    fn user_key_exists(&self, path: &str) -> Result<bool, &'static str>;
    /// `HKLM\<path>`'s value `name` (empty for the default value),
    /// unexpanded.
    fn machine(&self, path: &str, name: &str) -> Result<Registry, &'static str>;
}

/// `SERVICE_STATUS_PROCESS`'s members the check reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ServiceStatus {
    pub(crate) state: u32,
    pub(crate) kind: u32,
    pub(crate) process_id: u32,
}

/// The service manager and process reads of `RequireRunningService`.
pub(crate) trait Services {
    /// VSSrv's status; any failure to open the manager or the service or to
    /// query it is managed's `InvalidOperationException`.
    fn status(&self) -> Result<ServiceStatus, &'static str>;
    /// A process's full image path, `None` when it cannot be queried.
    fn process_image(&self, process_id: u32) -> Option<String>;
}

/// A braced registry GUID as the `u128` of its canonical text, which
/// `GUID::from_u128` takes.
pub(crate) fn guid(text: &str) -> u128 {
    let hex: String = text
        .trim_start_matches('{')
        .trim_end_matches('}')
        .split('-')
        .collect();
    u128::from_str_radix(&hex, 16).expect("a reviewed GUID")
}

/// Managed `IsExactServerPath`: no arguments, relative paths, variables or
/// resource suffixes; one pair of surrounding quotes is allowed.
pub(crate) fn is_exact_server_path(value: &str, expected: &str) -> bool {
    let unquoted = if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        &value[1..value.len() - 1]
    } else {
        value
    };
    eq_ci(unquoted, expected)
}

fn require_value(
    registry: &impl ComRegistry,
    path: &str,
    name: &str,
    expected: &str,
) -> Result<(), &'static str> {
    match registry.machine(path, name)? {
        Registry::Text(actual) if eq_ci(&actual, expected) => Ok(()),
        _ => Err(INVALID_DATA),
    }
}

fn require_path_value(
    registry: &impl ComRegistry,
    path: &str,
    name: &str,
    expected: &str,
) -> Result<(), &'static str> {
    match registry.machine(path, name)? {
        Registry::Text(actual) if is_exact_server_path(&actual, expected) => Ok(()),
        _ => Err(INVALID_DATA),
    }
}

fn reject_key(registry: &impl ComRegistry, path: &str) -> Result<(), &'static str> {
    match registry.machine(path, "")? {
        Registry::NoKey => Ok(()),
        _ => Err(INVALID_DATA),
    }
}

/// Managed `CheckRegistration` for the server at `server` (System32's
/// `VSSrv.exe`), in its order.
pub(crate) fn verify_registration(
    registry: &impl ComRegistry,
    system: &str,
) -> Result<(), &'static str> {
    let server = paths::combine(system, SERVER);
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
        if registry.user_key_exists(&format!(r"Software\Classes\{path}"))? {
            return Err(INVALID_DATA);
        }
    }
    for class in [SETTINGS_CLASS, THX_CLASS] {
        let path = format!(r"Software\Classes\CLSID\{class}");
        require_value(registry, &path, "AppID", APP_ID)?;
        require_value(registry, &format!(r"{path}\TypeLib"), "", TYPE_LIBRARY)?;
        require_path_value(registry, &format!(r"{path}\LocalServer32"), "", &server)?;
        for redirection in [
            "InprocServer32",
            "InprocHandler32",
            "TreatAs",
            "AutoTreatAs",
        ] {
            reject_key(registry, &format!(r"{path}\{redirection}"))?;
        }
    }
    let app = format!(r"Software\Classes\AppID\{APP_ID}");
    require_value(registry, &app, "LocalService", SERVICE)?;
    for name in [
        "DllSurrogate",
        "RemoteServerName",
        "RunAs",
        "ServiceParameters",
    ] {
        // Any value of any type is an activation override.
        if !matches!(registry.machine(&app, name)?, Registry::NoValue) {
            return Err(INVALID_DATA);
        }
    }
    for interface in [SETTINGS_INTERFACE, THX_INTERFACE] {
        let path = format!(r"Software\Classes\Interface\{interface}");
        require_value(
            registry,
            &format!(r"{path}\ProxyStubClsid32"),
            "",
            UNIVERSAL_MARSHALER,
        )?;
        require_value(registry, &format!(r"{path}\TypeLib"), "", TYPE_LIBRARY)?;
        require_value(registry, &format!(r"{path}\TypeLib"), "Version", "1.0")?;
    }
    let proxy = format!(r"Software\Classes\CLSID\{UNIVERSAL_MARSHALER}");
    require_path_value(
        registry,
        &format!(r"{proxy}\InprocServer32"),
        "",
        &paths::combine(system, "oleaut32.dll"),
    )?;
    reject_key(registry, &format!(r"{proxy}\TreatAs"))?;
    reject_key(registry, &format!(r"{proxy}\AutoTreatAs"))?;
    require_path_value(
        registry,
        &format!(r"Software\Classes\TypeLib\{TYPE_LIBRARY}\1.0\0\win64"),
        "",
        &server,
    )
}

/// Managed `RequireRunningService`: the running own-process VSSrv service's
/// process ID, when that process and its configured image are `server`.
pub(crate) fn running_service(
    services: &impl Services,
    registry: &impl ComRegistry,
    server: &str,
) -> Result<u32, &'static str> {
    let status = services.status()?;
    if status.state != RUNNING || status.kind != OWN_PROCESS || status.process_id == 0 {
        return Err(INVALID_OPERATION);
    }
    if !services
        .process_image(status.process_id)
        .is_some_and(|image| is_exact_server_path(&image, server))
    {
        return Err(INVALID_DATA);
    }
    require_path_value(
        registry,
        r"SYSTEM\CurrentControlSet\Services\VSSrv",
        "ImagePath",
        server,
    )?;
    Ok(status.process_id)
}

#[cfg(test)]
pub(super) mod tests;
