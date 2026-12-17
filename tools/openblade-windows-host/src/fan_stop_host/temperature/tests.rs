//! The guardian's temperature source over in-memory CPU helpers and a
//! scripted GPU behind a fake NVML: the real supervisor, sampler, reader
//! threads and sampler worker. Nothing here launches a process, inspects
//! PawnIO, reads Windows GPU state or loads nvml.dll. No test build
//! compiles the code that would, and the last tests pin that and the names
//! a test must still not use.

use super::super::tests::{BINDING, CONSOLE, Volatile, ended, eventually};
use super::super::{MonotonicClock, SamplerSources, SamplerWorker};
use super::*;
use crate::cpu_worker::{
    Exit,
    protocol::{MilliCelsius, REQUEST_LENGTH, Reply, Sequence},
};
use crate::fan_stop_owner::Safety;
use crate::gpu_sampler::{
    LEASE, NvmlSession, Power, Probes, Sampler,
    fake::{FakeNvml, Hold, READ, calls},
};
use openblade_domain::fan_stop::{EndReason, FanStopSettings, end_mode};
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    path::Path,
    sync::{Mutex, atomic::AtomicUsize},
    time::Instant,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex},
    sync::watch,
};

// -------------------------------------------------------------- the helpers

/// One helper's replies after its Ready, in milli-Celsius and in order. None
/// leaves that request unanswered, and a request past the end is answered
/// Unavailable.
type Script = Vec<Option<i32>>;

/// The helpers a source attaches, in order, and what it did to them.
#[derive(Clone, Default)]
struct Helpers {
    queue: Arc<Mutex<VecDeque<io::Result<Script>>>>,
    attached: Arc<AtomicUsize>,
    /// Each attached helper's stop request, as its launcher would see it.
    stops: Arc<Mutex<Vec<watch::Receiver<Option<tokio::time::Instant>>>>>,
}

impl Helpers {
    fn serving(script: Script) -> Self {
        let helpers = Self::default();
        helpers.queue.lock().unwrap().push_back(Ok(script));
        helpers
    }

    fn failing(kind: io::ErrorKind) -> Self {
        let helpers = Self::default();
        helpers.queue.lock().unwrap().push_back(Err(kind.into()));
        helpers
    }

    fn attached(&self) -> usize {
        self.attached.load(Ordering::SeqCst)
    }

    /// Whether the source asked the helper it attached at `index` to stop.
    fn stop_requested(&self, index: usize) -> bool {
        self.stops
            .lock()
            .unwrap()
            .get(index)
            .is_some_and(|stop| stop.has_changed().is_err() || stop.borrow().is_some())
    }

    /// The source's launcher: the next helper, or NotFound with none left.
    fn attach(&self) -> impl FnMut() -> io::Result<PrivateChild<DuplexStream>> + Send + 'static {
        let helpers = self.clone();
        move || {
            helpers.attached.fetch_add(1, Ordering::SeqCst);
            let script = helpers
                .queue
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err(io::ErrorKind::NotFound.into()))?;
            let (io, peer) = duplex(64);
            let (stop, stopped) = watch::channel(None);
            let (exit, exited) = watch::channel(Exit::Pending);
            helpers.stops.lock().unwrap().push(stopped.clone());
            tokio::spawn(helper(peer, script, stopped, exit));
            Ok(PrivateChild {
                io,
                stop,
                exit: exited,
            })
        }
    }
}

/// A helper process: Ready to its first request, then its script, until its
/// input ends or it is asked to stop, when its process handle signals.
async fn helper(
    mut peer: DuplexStream,
    script: Script,
    mut stop: watch::Receiver<Option<tokio::time::Instant>>,
    exit: watch::Sender<Exit>,
) {
    let mut script = VecDeque::from(script);
    let mut ready = false;
    tokio::select! {
        () = async {
            let mut frame = [0; REQUEST_LENGTH];
            while peer.read_exact(&mut frame).await.is_ok() {
                let sequence = Sequence::decode(&frame).expect("a request");
                let reply = if !ready {
                    ready = true;
                    Reply::Ready
                } else {
                    match script.pop_front() {
                        Some(Some(milli)) => Reply::Value(MilliCelsius::new(milli).unwrap()),
                        Some(None) => std::future::pending().await,
                        None => Reply::Unavailable,
                    }
                };
                if peer.write_all(&reply.encode(sequence)).await.is_err() {
                    break;
                }
            }
        } => {}
        _ = stop.wait_for(Option::is_some) => {}
    }
    exit.send_replace(Exit::Confirmed);
}

// ------------------------------------------------------------------ the GPU

/// A GPU whose workload and D-state the test sets, behind a fake NVML.
/// `hold`, when set, blocks each workload read.
#[derive(Clone)]
struct Gpu {
    state: Arc<Mutex<(Option<bool>, Power)>>,
    workloads: Arc<AtomicUsize>,
    hold: Option<Hold>,
    nvml: FakeNvml,
}

struct GpuProbes(Gpu);

impl Probes for GpuProbes {
    fn workload(&mut self) -> Option<bool> {
        self.0.workloads.fetch_add(1, Ordering::SeqCst);
        if let Some(hold) = &self.0.hold {
            hold.wait();
        }
        self.0.state.lock().unwrap().0
    }

    fn power(&mut self) -> Power {
        self.0.state.lock().unwrap().1
    }
}

impl Gpu {
    fn new(workload: Option<bool>, power: Power) -> Self {
        Self {
            state: Arc::new(Mutex::new((workload, power))),
            workloads: Arc::new(AtomicUsize::new(0)),
            hold: None,
            nvml: FakeNvml::new(52),
        }
    }

    fn set(&self, workload: Option<bool>, power: Power) {
        *self.state.lock().unwrap() = (workload, power);
    }

    fn workloads(&self) -> usize {
        self.workloads.load(Ordering::SeqCst)
    }

    /// The sampler the source's GPU thread builds, with a lease of `lease`.
    fn factory(&self, lease: Duration) -> Factory {
        let gpu = self.clone();
        Box::new(move || {
            let nvml = gpu.nvml.clone();
            Sampler::new(
                Box::new(GpuProbes(gpu)),
                Box::new(NvmlSession::new(nvml)),
                Box::new(Instant::now),
            )
            .with_lease(lease)
        })
    }

    /// Waits until NVML has received exactly `expected`.
    fn wait_for(&self, expected: &[String]) {
        let until = Instant::now() + Duration::from_secs(5);
        while self.nvml.calls() != expected {
            assert!(Instant::now() < until, "{:?}", self.nvml.calls());
            thread::sleep(Duration::from_millis(5));
        }
    }
}

fn reading(cpu: Option<i32>, gpu: Option<i32>, inactive: bool, powered_down: bool) -> Reading {
    Reading {
        cpu,
        gpu,
        gpu_inactive: inactive,
        gpu_powered_down: powered_down,
    }
}

/// A cycle nobody cancelled.
fn live() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

// --------------------------------------------------------------- the source

/// Managed `PrepareAsync` confirms the helper without a temperature and
/// without a GPU read. Each read is then one fresh CPU sample, rounded up,
/// beside the GPU's: an unavailable sample is none, never the last value.
#[test]
fn prepare_readies_the_helper_and_each_read_is_one_fresh_sample() {
    let helpers = Helpers::serving(vec![Some(47_001), Some(52_000)]);
    let gpu = Gpu::new(Some(true), Power::On);
    let mut source = Temperatures::over(helpers.attach(), gpu.factory(LEASE));
    assert_eq!(source.prepare(), Ok(true));
    assert_eq!(gpu.workloads(), 0);
    assert_eq!(gpu.nvml.calls(), Vec::<String>::new());

    assert_eq!(
        source.read(false, &live()),
        Ok(reading(Some(48), Some(52), false, false))
    );
    assert_eq!(
        source.read(false, &live()),
        Ok(reading(Some(52), Some(52), false, false))
    );
    assert_eq!(
        source.read(false, &live()),
        Ok(reading(None, Some(52), false, false))
    );
    assert_eq!(helpers.attached(), 1);
    assert_eq!(gpu.workloads(), 3);
}

/// A helper that cannot start is not ready, and a read then has no CPU
/// temperature beside the GPU's.
#[test]
fn a_helper_that_cannot_start_is_not_ready_and_reads_no_cpu() {
    let helpers = Helpers::failing(io::ErrorKind::PermissionDenied);
    let gpu = Gpu::new(Some(true), Power::On);
    let mut source = Temperatures::over(helpers.attach(), gpu.factory(LEASE));
    assert_eq!(source.prepare(), Ok(false));
    assert_eq!(
        source.read(true, &live()),
        Ok(reading(None, Some(52), false, false))
    );
}

/// The end mode picks managed's reader. `ReadAsync` leaves a GPU without a
/// workload unread; `ReadForFanStopAsync` reads an awake one at once and
/// ends the session it opened. Neither calls NVML outside D0, and only a
/// GPU in D3 without a reported workload is powered down.
#[test]
fn the_end_mode_picks_the_managed_gpu_reader() {
    let helpers = Helpers::serving(vec![Some(40_000); 16]);
    let gpu = Gpu::new(Some(false), Power::On);
    let mut source = Temperatures::over(helpers.attach(), gpu.factory(LEASE));
    assert_eq!(source.prepare(), Ok(true));
    let session = calls(&[&["init"], &READ, &["shutdown"]]);

    // Idle and awake.
    assert_eq!(
        source.read(false, &live()),
        Ok(reading(Some(40), None, true, false))
    );
    assert_eq!(gpu.nvml.calls(), Vec::<String>::new());
    assert_eq!(
        source.read(true, &live()),
        Ok(reading(Some(40), Some(52), true, false))
    );
    assert_eq!(gpu.nvml.calls(), session);

    // Unavailable counters are neither a workload nor its absence.
    gpu.set(None, Power::On);
    assert_eq!(
        source.read(false, &live()),
        Ok(reading(Some(40), None, false, false))
    );
    assert_eq!(gpu.nvml.calls(), session);

    // D3: no NVML call from either reader.
    for (workload, inactive, powered_down) in [
        (Some(false), true, true),
        (None, false, true),
        (Some(true), false, false),
    ] {
        gpu.set(workload, Power::Down);
        for for_fan_stop in [false, true] {
            assert_eq!(
                source.read(for_fan_stop, &live()),
                Ok(reading(Some(40), None, inactive, powered_down)),
                "{workload:?} {for_fan_stop}"
            );
        }
    }
    assert_eq!(gpu.nvml.calls(), session);
}

/// `ReadAsync` holds the session across reads of an active GPU, and the GPU
/// thread ends it at the end of its lease when no read follows, as managed's
/// timer does. `ReadForFanStopAsync` never holds one.
#[test]
fn an_active_session_is_held_between_reads_and_ends_at_its_lease() {
    let helpers = Helpers::serving(vec![Some(40_000); 4]);
    let gpu = Gpu::new(Some(true), Power::On);
    // Longer than the sampler's own budget, within which a read ends a
    // session before it starts.
    let lease = Duration::from_secs(1);
    let mut source = Temperatures::over(helpers.attach(), gpu.factory(lease));
    assert_eq!(source.prepare(), Ok(true));
    let read = Instant::now();
    source.read(false, &live()).unwrap();
    source.read(false, &live()).unwrap();
    assert_eq!(gpu.nvml.calls(), calls(&[&["init"], &READ, &READ]));
    gpu.wait_for(&calls(&[&["init"], &READ, &READ, &["shutdown"]]));
    assert!(read.elapsed() >= lease);

    source.read(true, &live()).unwrap();
    assert_eq!(
        gpu.nvml.calls(),
        calls(&[
            &["init"],
            &READ,
            &READ,
            &["shutdown", "init"],
            &READ,
            &["shutdown"]
        ])
    );
}

/// A read whose cycle was cancelled before it began asks neither reader.
#[test]
fn a_read_cancelled_before_it_starts_asks_no_reader() {
    let helpers = Helpers::serving(vec![Some(40_000)]);
    let gpu = Gpu::new(Some(true), Power::On);
    let mut source = Temperatures::over(helpers.attach(), gpu.factory(LEASE));
    assert_eq!(
        source.read(false, &Arc::new(AtomicBool::new(true))),
        Err("OperationCanceledException".into())
    );
    assert_eq!(helpers.attached(), 0);
    assert_eq!(gpu.workloads(), 0);
}

/// A cycle cancelled during the workload read stops the GPU sample as
/// managed's token does: after that step, before the D-state read and any
/// NVML call. The read is not a reading even though both readers replied.
#[test]
fn a_cancelled_read_stops_the_gpu_sample_and_is_not_a_reading() {
    let helpers = Helpers::serving(vec![Some(40_000)]);
    let mut gpu = Gpu::new(Some(true), Power::On);
    let (hold, release, entries) = Hold::new();
    gpu.hold = Some(hold);
    let mut source = Temperatures::over(helpers.attach(), gpu.factory(LEASE));
    assert_eq!(source.prepare(), Ok(true));
    let cancel = Arc::new(AtomicBool::new(false));
    let cycle = cancel.clone();
    let read = thread::spawn(move || source.read(false, &cycle));
    entries.recv_timeout(Duration::from_secs(5)).unwrap();
    cancel.store(true, Ordering::Release);
    drop(release);
    assert_eq!(
        read.join().unwrap(),
        Err("OperationCanceledException".into())
    );
    assert_eq!(gpu.nvml.calls(), Vec::<String>::new());
}

/// Dropping the source retires a live helper and ends a held NVML session,
/// without a further read.
#[test]
fn dropping_the_source_retires_the_helper_and_ends_the_session() {
    let helpers = Helpers::serving(vec![Some(40_000)]);
    let gpu = Gpu::new(Some(true), Power::On);
    let mut source = Temperatures::over(helpers.attach(), gpu.factory(LEASE));
    assert_eq!(source.prepare(), Ok(true));
    source.read(false, &live()).unwrap();
    assert_eq!(gpu.nvml.calls(), calls(&[&["init"], &READ]));
    assert!(!helpers.stop_requested(0));
    drop(source);
    gpu.wait_for(&calls(&[&["init"], &READ, &["shutdown"]]));
    eventually(|| helpers.stop_requested(0));
}

/// A source whose readers could not start fails its preparation and every
/// read with that cause, not as a disposed source.
#[test]
fn a_source_whose_readers_did_not_start_reports_why() {
    let cause = not_started("GPU", &io::Error::from(io::ErrorKind::OutOfMemory));
    assert!(cause.starts_with("IOException: the GPU temperature reader did not start ("));
    let mut source = Temperatures {
        readers: Err(cause.clone()),
    };
    assert_eq!(source.prepare(), Err(cause.clone()));
    for for_fan_stop in [false, true] {
        assert_eq!(source.read(for_fan_stop, &live()), Err(cause.clone()));
    }
}

// ------------------------------------------------- under the sampler worker

fn custom() -> FanStopSettings {
    FanStopSettings {
        end_mode: end_mode::CUSTOM,
        ..FanStopSettings::default()
    }
}

fn sampler(source: Temperatures) -> SamplerWorker<MonotonicClock> {
    SamplerWorker::start(
        custom(),
        BINDING,
        MonotonicClock::new(),
        source,
        SamplerSources::new(Volatile { console: CONSOLE }, Arc::new(|| true)),
        &|| false,
    )
    .unwrap()
}

/// The sampler worker admits the source's fresh, complete reading, read
/// through `ReadForFanStopAsync` in the Custom end mode, and stopping it
/// drops the source, which retires the helper.
#[test]
fn the_sampler_admits_the_sources_fresh_complete_reading() {
    let helpers = Helpers::serving(vec![Some(40_000); 8]);
    let gpu = Gpu::new(Some(false), Power::On);
    gpu.nvml.script(|script| script.celsius = 40);
    let mut worker = sampler(Temperatures::over(helpers.attach(), gpu.factory(LEASE)));
    let initial = worker.wait_initial();
    assert!(initial.admitted, "{initial:?}");
    assert_eq!(initial.reading, reading(Some(40), Some(40), true, false));
    worker.stop();
    eventually(|| helpers.stop_requested(0));
}

/// A helper that stops answering has no CPU temperature once its own 1 s
/// bound has passed: the reading is incomplete, so Stop ends as a safety
/// condition, and the helper is retired.
#[test]
fn a_helper_that_stops_answering_leaves_the_reading_incomplete_and_ends_stop() {
    let helpers = Helpers::serving(vec![None]);
    let gpu = Gpu::new(Some(false), Power::On);
    gpu.nvml.script(|script| script.celsius = 40);
    let mut worker = sampler(Temperatures::over(helpers.attach(), gpu.factory(LEASE)));
    let initial = worker.wait_initial();
    assert!(ended(&initial, EndReason::SafetyCondition), "{initial:?}");
    assert_eq!(initial.reading, reading(None, Some(40), true, false));
    eventually(|| helpers.stop_requested(0));
}

// ----------------------------------------------- no test reaches a supplier

/// Every Rust source of the host crate by its path under the crate root,
/// without its comment lines.
fn sources() -> BTreeMap<String, String> {
    fn walk(root: &Path, directory: &Path, found: &mut BTreeMap<String, String>) {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, found);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let name = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .replace('\\', "/");
                let code = fs::read_to_string(&path)
                    .unwrap()
                    .lines()
                    .filter(|line| !line.trim_start().starts_with("//"))
                    .collect::<Vec<_>>()
                    .join("\n");
                found.insert(name, code);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = BTreeMap::new();
    for tree in ["src", "tests"] {
        walk(root, &root.join(tree), &mut found);
    }
    assert!(found.len() > 100, "{}", found.len());
    found
}

const SERVICE_CPU: &str = "src/windows/scm/installed/cpu_temperature.rs";
const SERVICE_GPU: &str = "src/windows/scm/installed/gpu_temperature.rs";
const SERVICE_SOURCE: &str = "src/windows/scm/installed/mailbox_read.rs";
const GUARDIAN_SOURCE: &str = "src/fan_stop_host/temperature.rs";
/// The process shell's composition of the owner's Windows host.
const GUARDIAN_COMPOSITION: &str = "src/fan_stop_process/windows.rs";

/// One way into a real OS supplier of the temperature readers, written in
/// two halves so this table is not itself a use, and every file that may
/// name it, in path order, with how often.
type Supplier = (&'static str, &'static str, &'static [(&'static str, usize)]);

const SUPPLIERS: &[Supplier] = &[
    // The PawnIO machine: read-only SCM, registry and device-node queries.
    (
        "pawnio::",
        "Windows",
        &[(GUARDIAN_SOURCE, 1), (SERVICE_CPU, 1)],
    ),
    // The installed helper's directory, which no test build resolves: the
    // launcher that names it, the test that reads it back and the test of
    // that refusal.
    (
        "Directory::",
        "Installed",
        &[
            ("src/cpu_worker/windows.rs", 1),
            ("src/cpu_worker/windows/tests.rs", 2),
        ],
    ),
    // The launcher of the installed helper. Its own test builds one to read
    // its fields and never attaches it.
    (
        "InstalledLauncher::",
        "new(",
        &[
            ("src/cpu_worker/windows/tests.rs", 1),
            (GUARDIAN_SOURCE, 1),
            (SERVICE_CPU, 1),
        ],
    ),
    // The Service's installed CPU reader, composed by its production source.
    (
        "cpu_temperature::Host::",
        "installed(",
        &[(SERVICE_SOURCE, 1)],
    ),
    // The Windows GPU probes and NVML: the sampler's production factory
    // under the name both processes use, the Service's re-export and the
    // two production sources.
    (
        "windows_",
        "sampler",
        &[
            (GUARDIAN_SOURCE, 1),
            ("src/gpu_sampler.rs", 1),
            (SERVICE_GPU, 1),
            (SERVICE_SOURCE, 1),
        ],
    ),
    // The NVML loader's callers: the GPU temperature and clock-offset
    // libraries. Under test it loads nothing.
    (
        "nvml_library::",
        "load(",
        &[
            ("src/gpu_sampler/windows.rs", 1),
            ("src/windows/scm/installed/gpu_clock_offsets_windows.rs", 1),
        ],
    ),
    // The guardian's production source and its one caller, the process
    // shell's production composition of the owner's host.
    ("Temperatures::", "installed", &[(GUARDIAN_COMPOSITION, 1)]),
];

/// No test, fixture or other composition names a way into a real supplier:
/// only the files listed do, exactly as often as listed. This is a tripwire
/// for the names a test build can still compile (the helper's launcher and
/// the production sources); what the next test pins is what keeps a test
/// from the suppliers themselves.
#[test]
fn only_the_production_compositions_name_a_real_supplier() {
    let sources = sources();
    for (head, tail, allowed) in SUPPLIERS {
        let name = format!("{head}{tail}");
        let found = sources
            .iter()
            .map(|(file, code)| (file.as_str(), code.matches(&name).count()))
            .filter(|(_, count)| *count > 0)
            .collect::<Vec<_>>();
        assert_eq!(found, allowed.to_vec(), "{name}");
    }
}

/// What keeps a real supplier out of every test build is in place: no test
/// build compiles the NVML loader's Windows side, its gate, WinVerifyTrust,
/// its cache, the PawnIO machine or the Windows GPU probes, the installed
/// helper's directory does not resolve, and the production sources that
/// compose them do not exist.
#[test]
fn the_test_builds_compile_no_real_supplier() {
    let sources = sources();
    let has = |file: &str, code: &str| {
        assert!(sources[file].contains(code), "{file} lacks:\n{code}");
    };
    let loader = "src/nvml_library.rs";
    has(loader, "#[cfg(not(test))]\nmod windows;");
    has(
        loader,
        "#[cfg(not(test))]\npub(crate) fn load<T>(\n    caller: &'static str,",
    );
    has(
        loader,
        "#[cfg(test)]\npub(crate) fn load<T>(_: &'static str, _: impl FnOnce(&Module) -> Option<T>) -> Option<T> {\n    None\n}",
    );
    has(
        loader,
        "#[cfg(not(test))]\nstatic GATE: Gate = Gate::new();",
    );
    assert_eq!(sources[loader].matches("fn load<T>(").count(), 2);
    assert_eq!(sources[loader].matches("mod windows;").count(), 1);

    let trust = "src/driver_trust.rs";
    has(trust, "#[cfg(not(test))]\npub(crate) mod windows;");
    assert_eq!(sources[trust].matches("mod windows;").count(), 1);
    has(
        "src/driver_trust/package.rs",
        "#[cfg(not(test))]\npub(crate) fn trust_cache() ->",
    );

    let untested = "#[cfg(all(windows, not(test)))]\n";
    let pawnio = "src/pawnio.rs";
    has(
        pawnio,
        &format!("{untested}mod windows;\n{untested}pub(crate) use windows::Windows;"),
    );
    assert_eq!(sources[pawnio].matches("mod windows;").count(), 1);
    // Spelled in halves, as the suppliers above are.
    let probes = ["windows_", "sampler"].concat();
    let sampler = "src/gpu_sampler.rs";
    has(
        sampler,
        &format!("{untested}mod windows;\n{untested}pub(crate) use windows::sampler as {probes};"),
    );
    assert_eq!(sources[sampler].matches("mod windows;").count(), 1);

    let features = "    any(\n        feature = \"service-live-readings-v1\",\n        feature = \"service-fan-stop-guardian-host-v1\"\n    )\n))]\nfn installed_directory() -> io::Result<PathBuf> {\n";
    let launcher = "src/cpu_worker/windows.rs";
    has(
        launcher,
        "            Self::Installed => installed_directory(),",
    );
    has(
        launcher,
        &format!("#[cfg(all(\n    test,\n{features}    Err(io::ErrorKind::Unsupported.into())\n}}"),
    );
    has(
        launcher,
        &format!(
            "#[cfg(all(\n    not(test),\n{features}    Ok(crate::service_install_identity::program_files()?"
        ),
    );
    assert_eq!(
        sources[launcher].matches("fn installed_directory(").count(),
        2
    );
    assert_eq!(sources[launcher].matches("program_files()").count(), 1);

    // The production sources that compose those suppliers.
    has(
        GUARDIAN_SOURCE,
        "    #[cfg(not(test))]\n    pub fn installed() -> Self {",
    );
    // Its one caller is production-only too: the test build's twin refuses.
    has(
        GUARDIAN_COMPOSITION,
        "#[cfg(not(test))]\nfn owner_host(request: &StopRequest, shell: Shell)",
    );
    has(
        GUARDIAN_COMPOSITION,
        "#[cfg(test)]\nfn owner_host(_: &StopRequest, _: Shell) -> Result<(Composed, MonotonicClock), Failure> {\n    Err(",
    );
    assert_eq!(
        sources[GUARDIAN_COMPOSITION]
            .matches("fn owner_host(")
            .count(),
        2
    );
    has(
        SERVICE_CPU,
        "    #[cfg(all(windows, not(test)))]\n    pub(super) fn installed() -> Self {",
    );
    has(
        SERVICE_GPU,
        &format!("#[cfg(not(test))]\npub(super) use crate::gpu_sampler::{probes};"),
    );
    has(
        SERVICE_SOURCE,
        &format!(
            "            #[cfg(not(test))]\n            gpu: Rc::new(gpu_temperature::Host::new(\n                gpu_temperature::{probes}(),\n            )),\n            #[cfg(not(test))]\n            cpu: Rc::new(cpu_temperature::Host::{}",
            "installed()),"
        ),
    );
}

/// The shared readers are private modules of the two crate roots that host
/// a process, behind that process's features, and of nothing else: a copy
/// compiled anywhere else would not carry its own crate's test stubs. The
/// driver trust module is also a private module of the Agent's crate root,
/// behind the THX audio feature, whose helper verifies the client the same
/// way.
#[test]
fn the_shared_readers_are_private_to_the_two_process_hosts() {
    let sources = sources();
    let guardian = "#[cfg(all(windows, feature = \"service-fan-stop-guardian-host-v1\"))]\n";
    let library = &sources["src/lib.rs"];
    let service = &sources["src/installed_main.rs"];
    let agent = &sources["src/installed_agent_main.rs"];
    for module in ["driver_trust", "gpu_sampler", "nvml_library", "pawnio"] {
        let declaration = format!("mod {module};");
        let declared = sources
            .iter()
            .filter(|(_, code)| {
                code.lines()
                    .any(|line| line.trim_start().ends_with(&declaration))
            })
            .map(|(file, _)| file.as_str())
            .collect::<Vec<_>>();
        let expected: &[&str] = if module == "driver_trust" {
            &[
                "src/installed_agent_main.rs",
                "src/installed_main.rs",
                "src/lib.rs",
            ]
        } else {
            &["src/installed_main.rs", "src/lib.rs"]
        };
        assert_eq!(declared, expected, "{module}");
        for root in [library, service] {
            assert_eq!(root.matches(&declaration).count(), 1, "{module}");
            assert!(root.contains(&format!("\nmod {module};")), "{module}");
        }
        // No file reaches one by path instead of through its crate root.
        for (file, code) in &sources {
            assert!(
                !code.contains(&format!("#[path = \"{module}")),
                "{file} {module}"
            );
        }
    }
    // The dead-code allowance is the only line between the guardian's gate
    // and its trust module.
    assert!(library.contains(&format!("{guardian}#[allow(dead_code)]\nmod driver_trust;")));
    assert_eq!(agent.matches("mod driver_trust;").count(), 1);
    assert!(agent.contains(
        "#[cfg(all(windows, feature = \"agent-thx-audio-v1\"))]\n\
         #[allow(dead_code)] // Shared with the Service's driver API backends.\n\
         mod driver_trust;"
    ));
    for module in ["gpu_sampler", "nvml_library", "pawnio"] {
        assert!(
            library.contains(&format!("{guardian}mod {module};")),
            "{module}"
        );
    }
}
