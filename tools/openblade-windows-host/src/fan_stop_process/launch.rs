//! The guardian's command line: the two roles managed `Program.Main` admits
//! (`OpenBlade.FanStop.Guardian/Program.cs` 25-45) and the proxy's owner
//! command line (`So6120GuardianProcess.AppendArgument`, 253-272).
//!
//! The Service's guardian client builds the proxy's command line here too
//! ([`pipe_name`], [`proxy_arguments`]), so the launch and its admission
//! cannot drift apart.
#![cfg_attr(
    not(feature = "service-fan-stop-guardian-host-v1"),
    allow(dead_code, reason = "the client launches the proxy only")
)]

#[cfg(feature = "service-fan-stop-guardian-host-v1")]
use super::handles::Observed;
use openblade_domain::fan_stop::reservation::{DIRECTORY, OperationId};

/// The installed guardian image's name (managed `Program.cs` 20-21). The
/// native build installs under the same name.
pub const IMAGE_NAME: &str = "OpenBlade.FanStop.Guardian.exe";

/// The Service image the reservation's process must run (managed
/// `Program.cs` 31-32): beside the guardian.
pub const SERVICE_IMAGE_NAME: &str = "OpenBlade.Service.exe";

/// Managed's pipe-name prefix and its bound in UTF-16 units.
const PIPE_PREFIX: &str = "OpenBlade.FanStop.";
const PIPE_UNITS: usize = 128;

/// What both roles carry: the Service's pipe, the reserved run and the
/// store directory.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Run {
    pub pipe: String,
    pub operation: OperationId,
    pub store: String,
}

/// The guardian's role.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Role {
    /// The Service's direct child: it builds the private caller job, starts
    /// the owner outside it and relays liveness. It holds no hardware.
    Proxy(Run),
    /// The hardware owner, with the three handles the proxy let it inherit.
    Owner {
        run: Run,
        control: usize,
        job: usize,
        caller: usize,
    },
}

/// Managed `NumberStyles.None`: ASCII digits only, positive, in range.
fn handle(text: &str) -> Option<usize> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value = text.parse::<i64>().ok()?;
    (value > 0).then_some(usize::try_from(value).ok()?)
}

/// A local, drive-qualified, already normalized path whose last component
/// is the store's (managed: `Path.IsPathFullyQualified`, and
/// `Path.Combine(Path.GetFullPath(parent), "FanStopGuardian")` equal to it
/// ignoring case). Normalization is refused rather than applied: a `.` or
/// `..` component, an empty component, a forward slash, or a component
/// `GetFullPath` would trim. Managed's `VerifyProtectedPath` refuses UNC
/// paths later; here they are refused at once.
fn store_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    let Some(rest) = path.get(3..) else {
        return false;
    };
    if !(bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\')
        || path.contains('/')
    {
        return false;
    }
    let components: Vec<&str> = rest.split('\\').collect();
    components.len() >= 2
        && components.iter().all(|component| {
            !component.is_empty()
                && *component != "."
                && *component != ".."
                && !component.ends_with(['.', ' '])
        })
        && components
            .last()
            .is_some_and(|last| last.eq_ignore_ascii_case(DIRECTORY))
}

/// Managed's argument admission after the image checks (`Program.cs`
/// 25-29, 33-38). `args` excludes the image path.
pub fn parse(args: &[String]) -> Option<Role> {
    if args.len() != 4 && args.len() != 10 {
        return None;
    }
    // Managed refuses `Guid.Empty`.
    let operation = OperationId::parse_compact(&args[2])
        .filter(|operation| *operation != OperationId::EMPTY)?;
    let pipe = &args[1];
    if !pipe.starts_with(PIPE_PREFIX)
        || pipe.encode_utf16().count() > PIPE_UNITS
        || !store_path(&args[3])
    {
        return None;
    }
    let run = Run {
        pipe: pipe.clone(),
        operation,
        store: args[3].clone(),
    };
    match args {
        [role, ..] if args.len() == 4 && role == "--proxy" => Some(Role::Proxy(run)),
        [
            role,
            _,
            _,
            _,
            control_flag,
            control,
            job_flag,
            job,
            caller_flag,
            caller,
        ] if role == "--owner"
            && control_flag == "--control"
            && job_flag == "--job"
            && caller_flag == "--caller" =>
        {
            Some(Role::Owner {
                run,
                control: handle(control)?,
                job: handle(job)?,
                caller: handle(caller)?,
            })
        }
        _ => None,
    }
}

/// The Service's pipe for `operation`: managed's prefix and the Service's
/// process id, then the operation's compact form where managed draws a
/// fresh GUID (`WindowsFanStopGuardianClient.cs` 77). An operation runs at
/// most once, and the server is created as the first instance, so a name in
/// use refuses the run instead of joining another.
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
pub fn pipe_name(service_pid: u32, operation: OperationId) -> String {
    format!("{PIPE_PREFIX}{service_pid}.{}", operation.compact())
}

/// The proxy's arguments, as the Service passes them
/// (`WindowsFanStopGuardianClient.cs` 92-93).
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
pub fn proxy_arguments(run: &Run) -> Vec<String> {
    vec![
        "--proxy".into(),
        run.pipe.clone(),
        run.operation.compact(),
        run.store.clone(),
    ]
}

/// The owner's arguments, as the proxy passes them (`Program.cs` 59-62).
pub fn owner_arguments(run: &Run, control: usize, job: usize, caller: usize) -> Vec<String> {
    vec![
        "--owner".into(),
        run.pipe.clone(),
        run.operation.compact(),
        run.store.clone(),
        "--control".into(),
        control.to_string(),
        "--job".into(),
        job.to_string(),
        "--caller".into(),
        caller.to_string(),
    ]
}

/// Managed `AppendArgument`: every argument quoted, a run of backslashes
/// doubled before an embedded or the closing quote. `None` for an argument
/// with a NUL.
pub fn command_line<S: AsRef<str>>(arguments: &[S]) -> Option<String> {
    let mut line = String::new();
    for (index, argument) in arguments.iter().enumerate() {
        let argument = argument.as_ref();
        if argument.contains('\0') {
            return None;
        }
        if index > 0 {
            line.push(' ');
        }
        line.push('"');
        let mut backslashes = 0;
        for character in argument.chars() {
            if character == '\\' {
                backslashes += 1;
                continue;
            }
            let run = if character == '"' {
                2 * backslashes + 1
            } else {
                backslashes
            };
            line.extend(core::iter::repeat_n('\\', run));
            line.push(character);
            backslashes = 0;
        }
        line.extend(core::iter::repeat_n('\\', 2 * backslashes));
        line.push('"');
    }
    Some(line)
}

/// The proxy's liveness byte every 500 ms (`Program.cs` 72): a renewal
/// while the Service runs, Auto once it has exited, and none once its
/// evidence is lost: the pump ends and the owner reads the control pipe's
/// end (managed's `catch`).
#[cfg(feature = "service-fan-stop-guardian-host-v1")]
pub const fn proxy_signal(service: Observed) -> Option<u8> {
    match service {
        Observed::Running => Some(1),
        Observed::Exited => Some(2),
        Observed::Lost => None,
    }
}

/// .NET `DateTime` ticks at the Windows `FILETIME` epoch, 1601-01-01.
const FILETIME_EPOCH: u64 = 504_911_232_000_000_000;

/// .NET `DateTime` UTC ticks for a Windows `FILETIME` (managed
/// `Process.StartTime.ToUniversalTime().Ticks`).
pub const fn utc_ticks(filetime: u64) -> Option<i64> {
    match filetime.checked_add(FILETIME_EPOCH) {
        Some(ticks) if ticks <= i64::MAX as u64 => Some(ticks as i64),
        _ => None,
    }
}

/// The inverse of [`utc_ticks`]: the reserved Service's start time as the
/// `FILETIME` its process reports.
pub fn filetime(utc_ticks: i64) -> Option<u64> {
    u64::try_from(utc_ticks).ok()?.checked_sub(FILETIME_EPOCH)
}
