//! The Controllers stage's classification over scripted enumerations. No
//! test reads the process list or SCM.

use super::{
    Batch, CONTROLLER_PROCESSES, INTERNAL_NAME_ONLY_ALIASES, KNOWN_ALIASES, MAX_SERVICE_BUFFER,
    MAX_SERVICE_CALLS, ServiceRow, buffer_text, classify, controller_service, enumerate_services,
    known_controller_process, process_name,
};
use openblade_domain::fan_stop::admission::{SourceError, capture::Controllers};
use std::cell::RefCell;
use windows_sys::Win32::System::Services::ENUM_SERVICE_STATUS_PROCESSW;

fn process(pid: u32, name: &str) -> (u32, String) {
    (pid, name.to_owned())
}

fn service(name: &str, display_name: &str, state: u32) -> ServiceRow {
    ServiceRow {
        name: name.to_owned(),
        display_name: display_name.to_owned(),
        state,
    }
}

const STOPPED: u32 = 1;
const RUNNING: u32 = 4;
const PAUSED: u32 = 7;

#[test]
fn an_idle_host_detects_nothing_and_records_the_writer() {
    let controllers = classify(
        &[
            process(4, "System"),
            process(42, "OpenBlade.Service"),
            process(77, "explorer"),
        ],
        &[
            service("OpenBlade", "OpenBlade", RUNNING),
            service("RazerSynapseService", "Razer Synapse Service", STOPPED),
        ],
    );
    assert_eq!(
        controllers,
        Controllers {
            detected: Vec::new(),
            open_blade_status: Some(RUNNING),
            writer_pids: vec![42],
        }
    );
}

#[test]
fn controllers_are_listed_in_enumeration_order_without_merging() {
    let controllers = classify(
        &[
            process(10, "RazerAppEngine"),
            process(11, "openblade.service"),
            process(12, "RGS"),
            process(13, "razerappengine"),
            process(14, "OpenBlade.Service"),
        ],
        &[
            service("RGS", "Razer Gaming Services Updater", PAUSED),
            service("Chroma", "Razer Chroma SDK Server", 3),
            service("Other", "RGS", RUNNING),
        ],
    );
    assert_eq!(
        controllers.detected,
        ["RazerAppEngine", "RGS", "razerappengine", "RGS", "Chroma"]
    );
    assert_eq!(controllers.writer_pids, [11, 14]);
    // OpenBlade is not registered.
    assert_eq!(controllers.open_blade_status, None);
}

#[test]
fn every_service_state_but_stopped_is_detected() {
    for state in 1..=7 {
        let controllers = classify(&[], &[service("RazerSynapseService", "x", state)]);
        assert_eq!(controllers.detected.is_empty(), state == STOPPED, "{state}");
    }
}

#[test]
fn the_openblade_service_status_is_recorded_in_any_state() {
    for state in 1..=7 {
        let controllers = classify(&[], &[service("openblade", "OpenBlade", state)]);
        assert_eq!(controllers.open_blade_status, Some(state));
        assert!(controllers.detected.is_empty());
    }
}

#[test]
fn aliases_follow_managed_lists() {
    for name in [
        "RazerAppEngine",
        "razerwdl",
        "GameManagerService3",
        "razer_elevation_service",
        "RGS",
        "Razer Synapse Service",
        "RAZERSYNAPSESERVICE",
    ] {
        assert!(known_controller_process(name), "{name}");
    }
    for name in ["RazerAppEngine.exe", "Razer", "OpenBlade.Service", ""] {
        assert!(!known_controller_process(name), "{name}");
    }
    // RGS is an internal key name only, never a display name.
    assert!(controller_service("rgs", "Anything"));
    assert!(!controller_service("Anything", "RGS"));
    assert!(controller_service("Anything", "razer chroma stream server"));
    // Process-only names are not service aliases.
    assert!(!controller_service("RazerAppEngine", "razerwdl"));
}

fn image(text: &str) -> [u16; 260] {
    let mut units = [0u16; 260];
    for (unit, value) in units.iter_mut().zip(text.encode_utf16()) {
        *unit = value;
    }
    units
}

#[test]
fn process_names_drop_one_exe_extension_as_managed() {
    assert_eq!(process_name(&image("RazerAppEngine.exe")), "RazerAppEngine");
    assert_eq!(process_name(&image("RazerAppEngine.EXE")), "RazerAppEngine");
    assert_eq!(process_name(&image("tool.exe.exe")), "tool.exe");
    assert_eq!(process_name(&image("Registry")), "Registry");
    assert_eq!(process_name(&image("service.dll")), "service.dll");
    assert_eq!(process_name(&image(".exe")), "");
    assert_eq!(process_name(&image("exe")), "exe");
    assert_eq!(process_name(&image(r"C:\dir\RGS.exe")), "RGS");
    assert_eq!(process_name(&image("[System Process]")), "[System Process]");
    // A full buffer without a terminator keeps every unit.
    assert_eq!(process_name(&[0x41; 4]), "AAAA");
    assert_eq!(process_name(&[0x52, 0xD800, 0]), "R\u{FFFD}");
}

#[test]
fn controller_names_compare_as_managed_records() {
    use crate::fan_stop_admission::vectors::{boolean, rows, text};
    for row in rows("processes") {
        assert_eq!(
            known_controller_process(text(&row, "process")),
            boolean(&row, "known"),
            "{}",
            text(&row, "name")
        );
    }
    for row in rows("services") {
        assert_eq!(
            controller_service(text(&row, "service"), text(&row, "display")),
            boolean(&row, "matches"),
            "{}",
            text(&row, "name")
        );
    }
}

#[test]
fn the_name_lists_are_managed_lists() {
    use crate::fan_stop_admission::vectors::{boolean, rows, text, texts};
    let mut seen = Vec::new();
    for row in rows("lists") {
        let member = text(&row, "member");
        let listed: &[&str] = match member {
            "RazerControllerServiceAliases.KnownAliases" => KNOWN_ALIASES,
            "RazerControllerServiceAliases.InternalNameOnlyAliases" => INTERNAL_NAME_ONLY_ALIASES,
            "So6120WindowsSupervisedMetadata.AdditionalControllerProcesses" => CONTROLLER_PROCESSES,
            other => panic!("unknown managed list {other}"),
        };
        // Managed compares every list with OrdinalIgnoreCase.
        assert!(boolean(&row, "ignoresCase"), "{member}");
        let mut listed: Vec<String> = listed.iter().map(|name| (*name).to_owned()).collect();
        let mut managed = texts(&row, "values");
        listed.sort();
        managed.sort();
        assert_eq!(listed, managed, "{member}");
        seen.push(member.to_owned());
    }
    assert_eq!(seen.len(), 3);
}

// ------------------------------------------------------ service enumeration

const ENTRY: usize = size_of::<ENUM_SERVICE_STATUS_PROCESSW>();

fn text_bytes(text: &str) -> usize {
    (text.encode_utf16().count() + 1) * 2
}

/// The bytes `services` take as `EnumServicesStatusExW` lays them out.
fn bytes_for(services: &[ServiceRow]) -> usize {
    services
        .iter()
        .map(|service| ENTRY + text_bytes(&service.name) + text_bytes(&service.display_name))
        .sum()
}

/// Writes the leading `services` that fit into `buffer` as
/// `EnumServicesStatusExW` does: their entries first, then their strings.
fn lay_out(buffer: &mut [u64], services: &[ServiceRow]) -> usize {
    let capacity = buffer.len() * 8;
    let fit = (0..=services.len())
        .rev()
        .find(|&count| bytes_for(&services[..count]) <= capacity)
        .unwrap_or(0);
    let base = buffer.as_mut_ptr().cast::<u8>();
    let mut offset = fit * ENTRY;
    let mut place = |text: &str| {
        let at = offset;
        for (index, unit) in text.encode_utf16().chain([0]).enumerate() {
            // SAFETY: `bytes_for` kept every string inside the buffer.
            unsafe { base.add(at + index * 2).cast::<u16>().write(unit) };
        }
        offset += text_bytes(text);
        // SAFETY: as above.
        unsafe { base.add(at).cast::<u16>() }
    };
    for (index, service) in services[..fit].iter().enumerate() {
        let mut entry = ENUM_SERVICE_STATUS_PROCESSW {
            lpServiceName: place(&service.name),
            lpDisplayName: place(&service.display_name),
            ..Default::default()
        };
        entry.ServiceStatusProcess.dwCurrentState = service.state;
        // SAFETY: entries are aligned at the start of the u64 buffer.
        unsafe {
            base.cast::<ENUM_SERVICE_STATUS_PROCESSW>()
                .add(index)
                .write(entry);
        }
    }
    fit
}

/// The `(buffer bytes, resume handle)` of every call.
type Calls = RefCell<Vec<(usize, u32)>>;

/// An SCM holding `services` that answers as `EnumServicesStatusExW` does.
fn scm<'a>(
    services: &'a [ServiceRow],
    calls: &'a Calls,
) -> impl FnMut(&mut [u64], &mut u32) -> Result<Batch, u32> + 'a {
    move |buffer, resume| {
        calls.borrow_mut().push((buffer.len() * 8, *resume));
        let rest = &services[*resume as usize..];
        let fit = lay_out(buffer, rest);
        *resume += fit as u32;
        let done = fit == rest.len();
        Ok(Batch {
            done,
            needed: if done {
                0
            } else {
                bytes_for(&rest[fit..]) as u32
            },
            returned: fit as u32,
        })
    }
}

fn services(count: usize, display_length: usize) -> Vec<ServiceRow> {
    (0..count)
        .map(|index| service(&format!("svc{index}"), &"d".repeat(display_length), RUNNING))
        .collect()
}

#[test]
fn services_that_fit_are_read_in_one_call() {
    let services = vec![
        service("OpenBlade", "OpenBlade", RUNNING),
        service("RGS", "Razer Gaming Services Updater", PAUSED),
        service("Spooler", "Print Spooler", STOPPED),
    ];
    let calls = Calls::default();
    assert_eq!(enumerate_services(scm(&services, &calls)), Ok(services));
    assert_eq!(*calls.borrow(), [(64 * 1024, 0)]);
}

#[test]
fn a_longer_list_is_read_on_with_the_resume_handle() {
    let services = services(600, 100);
    assert!(bytes_for(&services) > 2 * 64 * 1024);
    let calls = Calls::default();
    assert_eq!(enumerate_services(scm(&services, &calls)), Ok(services));
    let calls = calls.borrow();
    assert!(calls.len() > 2);
    assert!(calls.iter().all(|&(bytes, _)| bytes == 64 * 1024));
    assert!(calls.windows(2).all(|pair| pair[0].1 < pair[1].1));
}

#[test]
fn a_buffer_too_small_for_one_entry_grows_to_the_need() {
    let services = vec![
        service("small", "Small", RUNNING),
        service("large", &"L".repeat(40_000), RUNNING),
        service("after", "After", STOPPED),
    ];
    let calls = Calls::default();
    assert_eq!(
        enumerate_services(scm(&services, &calls)),
        Ok(services.clone())
    );
    let calls = calls.borrow();
    assert_eq!(calls[0], (64 * 1024, 0));
    // The first call took only the small entry; the next took none and
    // reported the need; the third read on in a buffer that holds it.
    assert_eq!(calls[1], (64 * 1024, 1));
    assert_eq!(calls[2].1, 1);
    assert!(calls[2].0 >= bytes_for(&services[1..]));
    assert_eq!(calls.len(), 3);
}

#[test]
fn growth_is_refused_unless_the_need_exceeds_the_buffer_within_the_bound() {
    for needed in [0, 64 * 1024, MAX_SERVICE_BUFFER as u32 + 1, u32::MAX] {
        let mut calls = 0;
        let read = enumerate_services(|_, _| {
            calls += 1;
            Ok(Batch {
                done: false,
                needed,
                returned: 0,
            })
        });
        // Refused at once, not retried at the same size.
        assert_eq!((read, calls), (Err(SourceError::IO), 1), "{needed}");
    }
    // The bound itself is admitted.
    let mut sizes = Vec::new();
    let read = enumerate_services(|buffer, _| {
        sizes.push(buffer.len() * 8);
        Ok(Batch {
            done: sizes.len() > 1,
            needed: MAX_SERVICE_BUFFER as u32,
            returned: 0,
        })
    });
    assert_eq!(read, Ok(Vec::new()));
    assert_eq!(sizes, [64 * 1024, MAX_SERVICE_BUFFER]);
}

#[test]
fn an_enumeration_that_never_completes_fails_after_its_bound() {
    let services = services(1, 4);
    let mut calls = 0;
    let read = enumerate_services(|buffer, _| {
        calls += 1;
        lay_out(buffer, &services);
        Ok(Batch {
            done: false,
            needed: 1,
            returned: 1,
        })
    });
    assert_eq!(read, Err(SourceError::IO));
    assert_eq!(calls, MAX_SERVICE_CALLS);
}

#[test]
fn an_enumeration_error_fails_the_stage_with_its_hresult() {
    let read = enumerate_services(|_, _| Err(5));
    assert_eq!(read, Err(SourceError::win32(5)));
    assert_eq!(SourceError::win32(5).code, 0x8007_0005_u32 as i32);
}

#[test]
fn an_entry_count_beyond_the_buffer_fails() {
    let read = enumerate_services(|buffer, _| {
        Ok(Batch {
            done: true,
            needed: 0,
            returned: (buffer.len() * 8 / ENTRY + 1) as u32,
        })
    });
    assert_eq!(read, Err(SourceError::IO));
}

#[test]
fn an_entry_whose_name_lies_outside_the_buffer_fails() {
    let outside = [0x41u16, 0];
    let read = enumerate_services(|buffer, _| {
        let services = services(1, 4);
        lay_out(buffer, &services);
        // SAFETY: the first entry was just written.
        unsafe {
            (*buffer.as_mut_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>()).lpDisplayName =
                outside.as_ptr().cast_mut();
        }
        Ok(Batch {
            done: true,
            needed: 0,
            returned: 1,
        })
    });
    assert_eq!(read, Err(SourceError::IO));
}

#[test]
fn buffer_text_reads_only_terminated_aligned_text_inside_the_buffer() {
    let mut buffer = [0u64; 2];
    let units = buffer.as_mut_ptr().cast::<u16>();
    for (index, unit) in "ABC".encode_utf16().enumerate() {
        // SAFETY: inside the eight-unit buffer.
        unsafe { units.add(index).write(unit) };
    }
    let base = buffer.as_ptr().cast::<u16>();
    // Pointer arithmetic only: buffer_text must refuse before reading.
    let at = |units: isize| base.wrapping_offset(units);
    assert_eq!(buffer_text(&buffer, at(0)).as_deref(), Some("ABC"));
    assert_eq!(buffer_text(&buffer, at(1)).as_deref(), Some("BC"));
    assert_eq!(buffer_text(&buffer, at(3)).as_deref(), Some(""));
    assert_eq!(buffer_text(&buffer, at(-1)), None);
    assert_eq!(buffer_text(&buffer, at(8)), None);
    assert_eq!(
        buffer_text(&buffer, base.cast::<u8>().wrapping_add(1).cast()),
        None
    );
    // No terminator before the end.
    let full = [0x0041_0041_0041_0041u64; 2];
    assert_eq!(buffer_text(&full, full.as_ptr().cast()), None);
}
