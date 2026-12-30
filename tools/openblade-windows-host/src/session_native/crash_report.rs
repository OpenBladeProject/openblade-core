//! A crash file for each panic of the installed Agent, in
//! `%LOCALAPPDATA%\OpenBlade\Crashes` beside managed's (`CrashReportWriter`,
//! whose folder and file names it shares).
//!
//! The panic hook writes it on the panicking thread, before the panic unwinds
//! and before the Agent decides whether to end. It runs plain formatting, one
//! file write and the removal of the oldest files, takes no lock the panicking
//! thread could hold, and calls the hook that was there before. Nothing here
//! may panic, and a file that cannot be written is given up: Windows Error
//! Reporting still sees the crash.
//!
//! The file names the place, the thread, this build and the time. It carries a
//! message only when the panic's is a literal of this build. A formatted one
//! can hold a path or a device value, so the file says it was left out. That
//! includes `expect`: Rust formats its text before the hook sees it, and nothing
//! then tells it from one with values. The location still names the place.
use std::{
    fmt::Write as _,
    fs, io,
    panic::PanicHookInfo,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

use super::time::{self, Ticks};

const COMPONENT: &str = "OpenBlade.SessionAgent";
/// Managed `MaximumRetainedReports`.
const RETAINED: usize = 20;
/// How many files one Agent writes. Later panics are usually consequences of
/// the first, which must stay.
const PER_PROCESS: usize = 5;
const MAXIMUM_BYTES: usize = 8 * 1024;

/// Where this Agent's crash files go.
struct Reports {
    directory: PathBuf,
    process_id: u32,
    version: &'static str,
    started: AtomicUsize,
}

/// What a file says about one panic.
struct Panic<'a> {
    location: Option<&'a dyn std::fmt::Display>,
    thread: Option<&'a str>,
    /// Only a literal of this build.
    message: Option<&'static str>,
}

/// Write a crash file for every later panic of this process. Best effort: an
/// Agent without one runs as before. An elevated process, which the entry refuses,
/// never writes the user's folder.
pub(crate) fn install() {
    if !openblade_platform_windows::agent_diagnostics::ordinary_session() {
        return;
    }
    let Ok(directory) = super::user_environment::local_app_data() else {
        return;
    };
    install_in(directory.join("OpenBlade").join("Crashes"));
}

fn install_in(directory: PathBuf) {
    let reports = Reports {
        directory,
        process_id: std::process::id(),
        version: env!("OPENBLADE_PRODUCT_VERSION"),
        started: AtomicUsize::new(0),
    };
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        reports.record(info);
        previous(info);
    }));
}

impl Reports {
    fn record(&self, info: &PanicHookInfo<'_>) {
        let thread = std::thread::current();
        let location = info.location();
        let _ = self.write(
            &Panic {
                location: location
                    .as_ref()
                    .map(|location| location as &dyn std::fmt::Display),
                thread: thread.name(),
                message: info.payload().downcast_ref::<&'static str>().copied(),
            },
            time::now(),
        );
    }

    fn write(&self, panic: &Panic<'_>, now: Ticks) -> io::Result<()> {
        let ordinal = self.started.fetch_add(1, Ordering::Relaxed);
        if ordinal >= PER_PROCESS {
            return Ok(());
        }
        fs::create_dir_all(&self.directory)?;
        let name = format!(
            "{COMPONENT}-crash-{}-{}-{ordinal}.log",
            file_time(now),
            self.process_id
        );
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.directory.join(&name))?;
        io::Write::write_all(&mut file, self.text(panic, now).as_bytes())?;
        prune(&self.directory, &name)
    }

    /// Managed `FormatReport`'s first lines, without its paths.
    fn text(&self, panic: &Panic<'_>, now: Ticks) -> String {
        let mut text = String::new();
        let _ = write!(
            text,
            "OpenBlade crash report\r\nUTC time: {}\r\nSource: Panic\r\nComponent: {COMPONENT}\r\n\
             Version: {}\r\nProcess ID: {}\r\nThread: {}\r\nLocation: ",
            now.round_trip_text(),
            self.version,
            self.process_id,
            panic.thread.unwrap_or("unnamed"),
        );
        let _ = match panic.location {
            Some(location) => write!(text, "{location}"),
            None => write!(text, "unavailable"),
        };
        let _ = write!(
            text,
            "\r\nMessage: {}\r\n",
            panic
                .message
                .unwrap_or("left out, because it was built from values"),
        );
        if text.len() > MAXIMUM_BYTES {
            let end = (0..=MAXIMUM_BYTES)
                .rev()
                .find(|end| text.is_char_boundary(*end))
                .unwrap_or(0);
            text.truncate(end);
        }
        text
    }
}

/// Managed's `yyyyMMddTHHmmssfffZ`.
fn file_time(now: Ticks) -> String {
    let text = now.round_trip_text();
    let digits: String = text
        .chars()
        .filter(|character| character.is_ascii_digit() || *character == 'T')
        .collect();
    // Four fraction digits more than milliseconds.
    let milliseconds = digits.len().saturating_sub(4);
    format!("{}Z", digits.get(..milliseconds).unwrap_or(&digits))
}

/// Managed `PruneOldReports`: keep `written` and the newest others of the Agent,
/// either backend's, `RETAINED` in all. Their names sort by time.
fn prune(directory: &Path, written: &str) -> io::Result<()> {
    let prefix = format!("{COMPONENT}-crash-");
    let mut reports: Vec<_> = fs::read_dir(directory)?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with(&prefix) && name.ends_with(".log") && name != written)
        .collect();
    reports.sort_unstable();
    let old = reports.len().saturating_sub(RETAINED - 1);
    for name in &reports[..old] {
        // One that is held open is tried again after the next panic.
        let _ = fs::remove_file(directory.join(name));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{process::Command, thread};

    use super::*;
    use crate::session_native::tests::Scratch;

    const DIRECTORY: &str = "OPENBLADE_TEST_CRASH_DIRECTORY";

    fn now() -> Ticks {
        time::parse_round_trip_utc("2026-12-23T10:05:07.1239999Z").unwrap()
    }

    fn reports(directory: &Path) -> Reports {
        Reports {
            directory: directory.to_owned(),
            process_id: 4321,
            version: "0.93.3-nightly.126+01234567",
            started: AtomicUsize::new(0),
        }
    }

    fn names(directory: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort_unstable();
        names
    }

    const AT: Panic<'static> = Panic {
        location: Some(&r"src\agent.rs:7:9"),
        thread: Some("OpenBlade hooks"),
        message: Some("a literal"),
    };

    #[test]
    fn a_crash_file_names_the_place_the_thread_and_the_build() {
        let scratch = Scratch::new("crash");
        let directory = scratch.path().join("Crashes");
        reports(&directory).write(&AT, now()).unwrap();
        let name = "OpenBlade.SessionAgent-crash-20261223T100507123Z-4321-0.log";
        assert_eq!(names(&directory), [name]);
        assert_eq!(
            fs::read_to_string(directory.join(name)).unwrap(),
            "OpenBlade crash report\r\n\
             UTC time: 2026-12-23T10:05:07.1239999Z\r\n\
             Source: Panic\r\n\
             Component: OpenBlade.SessionAgent\r\n\
             Version: 0.93.3-nightly.126+01234567\r\n\
             Process ID: 4321\r\n\
             Thread: OpenBlade hooks\r\n\
             Location: src\\agent.rs:7:9\r\n\
             Message: a literal\r\n"
        );
    }

    #[test]
    fn a_crash_file_is_bounded_even_between_characters() {
        let scratch = Scratch::new("crash");
        let long: &'static str = Box::leak("\u{e9}".repeat(MAXIMUM_BYTES).into_boxed_str());
        for message in [long, Box::leak(format!("x{long}").into_boxed_str())] {
            let reports = reports(scratch.path());
            let text = reports.text(
                &Panic {
                    message: Some(message),
                    ..AT
                },
                now(),
            );
            assert!((MAXIMUM_BYTES - 1..=MAXIMUM_BYTES).contains(&text.len()));
            assert!(text.contains("agent.rs"));
        }
    }

    #[test]
    fn one_agent_writes_its_first_five_and_no_more() {
        let scratch = Scratch::new("crash");
        let reports = reports(scratch.path());
        for _ in 0..PER_PROCESS + 3 {
            reports.write(&AT, now()).unwrap();
        }
        let names = names(scratch.path());
        assert_eq!(names.len(), PER_PROCESS);
        assert!(names[0].ends_with("-0.log") && names[4].ends_with("-4.log"));
    }

    /// The folder keeps as many of the Agent's files as managed does, the new one
    /// among them whatever the clock says.
    #[test]
    fn the_oldest_agent_files_make_room_and_nothing_else_is_touched() {
        let scratch = Scratch::new("crash");
        let name = |day: usize| format!("{COMPONENT}-crash-202612{day:02}T000000000Z-1-0.log");
        for day in 1..=RETAINED + 1 {
            fs::write(scratch.path().join(name(day)), b"").unwrap();
        }
        let others = [
            "OpenBlade.SessionAgent-crash-20261201T000000000Z-1-0.txt",
            "OpenBlade.Tray-crash-20261201T000000000Z-1-0.log",
        ];
        for other in others {
            fs::write(scratch.path().join(other), b"").unwrap();
        }
        let earlier = time::parse_round_trip_utc("2026-01-01T00:00:00.0000000Z").unwrap();
        reports(scratch.path()).write(&AT, earlier).unwrap();
        let mut expected: Vec<_> = (3..=RETAINED + 1).map(name).collect();
        assert_eq!(expected.len(), RETAINED - 1);
        expected.push(format!("{COMPONENT}-crash-20260101T000000000Z-4321-0.log"));
        expected.extend(others.map(str::to_owned));
        expected.sort_unstable();
        assert_eq!(names(scratch.path()), expected);
    }

    /// The real hook, in a process of its own because it is process-wide.
    #[test]
    fn the_hook_records_each_panic_and_still_calls_the_one_before() {
        let scratch = Scratch::new("crash");
        let directory = scratch.path().join("Crashes");
        fs::create_dir(&directory).unwrap();
        for day in 1..=RETAINED {
            let old = format!("{COMPONENT}-crash-202512{day:02}T000000000Z-1-0.log");
            fs::write(directory.join(old), b"").unwrap();
        }
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "session_native::crash_report::tests::a_process_that_panics_twice",
                "--ignored",
                "--nocapture",
            ])
            .env(DIRECTORY, &directory)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        // The default hook still printed both.
        let printed = String::from_utf8_lossy(&output.stderr).into_owned()
            + &String::from_utf8_lossy(&output.stdout);
        assert!(printed.contains("the user's own path"), "{printed}");
        let mut names = names(&directory);
        let old = names.partition_point(|name| name.contains("-crash-2025"));
        assert_eq!(old, RETAINED - 2);
        let names = names.split_off(old);
        assert_eq!(names.len(), 2);
        let read = |ordinal: usize| {
            let name = names
                .iter()
                .find(|name| name.ends_with(&format!("-{ordinal}.log")))
                .unwrap();
            fs::read_to_string(directory.join(name)).unwrap()
        };
        let first = read(0);
        assert!(
            first.contains("Thread: OpenBlade test worker\r\n"),
            "{first}"
        );
        assert!(first.contains("crash_report.rs:"), "{first}");
        assert!(first.contains("Message: a fixed reason\r\n"), "{first}");
        let second = read(1);
        assert!(second.contains("Thread: unnamed\r\n"), "{second}");
        assert!(second.contains("Message: left out"), "{second}");
        assert!(!second.contains("own path"), "{second}");
    }

    #[test]
    #[ignore = "run by the_hook_records_each_panic_and_still_calls_the_one_before"]
    fn a_process_that_panics_twice() {
        let Some(directory) = std::env::var_os(DIRECTORY) else {
            return;
        };
        install_in(directory.into());
        let named = thread::Builder::new().name("OpenBlade test worker".into());
        assert!(
            named
                .spawn(|| panic!("a fixed reason"))
                .unwrap()
                .join()
                .is_err()
        );
        let path = String::from("the user's own path");
        assert!(thread::spawn(move || panic!("{path}")).join().is_err());
    }
}
