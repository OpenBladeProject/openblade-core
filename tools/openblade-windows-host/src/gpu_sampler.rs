//! Managed `SafeWindowsFanTemperatureSource`'s GPU half: the NVIDIA GPU
//! temperature from NVIDIA's user-mode NVML, behind two Windows reads that
//! never call an NVIDIA API. One implementation serves both processes that
//! read it: the Service's live readings and its automatic Fan Stop sample
//! (`installed::gpu_temperature`, `service-live-readings-v1`, the latter
//! with `service-fan-stop-guardian-client-v1`) and the Fan Stop guardian's
//! safety sampler (`fan_stop_host::temperature`,
//! `service-fan-stop-guardian-host-v1`). Each
//! compiles this module into its own crate, and no test build of either
//! compiles the Windows probes and NVML calls (`windows`), so no test can
//! read Windows GPU state or reach the NVML loader through them.
//!
//! 1. A workload: the WDDM GPU-engine counters of the NVIDIA adapter,
//!    collected twice 150 ms apart (`WindowsGpuActivitySource`). A process
//!    other than System (PID 4) above 0.1 % is a workload; System's copy
//!    engine pages video memory at the adapter's own power transitions.
//! 2. The adapter's latest D-state from SetupAPI `CM_POWER_DATA`
//!    (`WindowsNvidiaGpuPowerState`).
//!
//! NVML is called only for a D0 adapter, and a D-state other than D0 read
//! again right after the call discards the value. With a workload every
//! sample reads it. Without one (idle or unavailable counters) the reader
//! decides, as managed `ReadCoreAsync`'s flags do ([`Reader`]):
//!
//! - `ReadAsync` leaves the GPU unread.
//! - `ReadForFanStopAsync` reads it at once: an idle D0 GPU can still be hot.
//! - `ReadForLiveReadingsAsync` reuses the last valid D0 reading for
//!   `IDLE_INTERVAL`, and only while every sample since has reported D0;
//!   otherwise it reads NVML once the samples have reported D0 for
//!   `IDLE_DWELL`. So an idle GPU held in D0 is read at most once per
//!   `IDLE_INTERVAL` while its reads return a valid temperature and are not
//!   cancelled, and NVIDIA's own brief wakes open no NVML.
//!
//! Any sample that is not D0, including the recheck after a read, drops the
//! reading and restarts the dwell, except one cancelled right after its first
//! D-state read, which observes nothing, as managed's does.
//!
//! The session (`nvmlInit_v2` to `nvmlShutdown`) stays open only across
//! consecutive samples that read a valid temperature from an active, D0 GPU,
//! and for at most `LEASE` after the last one that renews it.
//! `ReadForFanStopAsync` never renews it: it borrows a session another reader
//! holds and ends one it opened itself. Any other sample ends it before it
//! returns, an idle read included, and so does a cancellation after the
//! D-state read; one during the workload read leaves it to its lease, as
//! managed's does. A sample starting within `SAMPLE_BUDGET` of the lease's
//! end ends it first, and the D-state read ends one whose lease ran out
//! during the Windows reads, so only a stalled Windows read can hold it past
//! the lease. Between samples the worker loop ends it on time ([`serve`]).
//! So a sample neither wakes a GPU that is not in D0 nor keeps it awake past
//! a workload by more than the lease.
//!
//! A missing driver, adapter or NVML, a failed call, a powered-down GPU and a
//! sensor outside managed's 10..=125 C all read as no temperature, as
//! managed's do.
use std::{
    collections::BTreeMap,
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

// Tests build their samplers over their own probes and sessions: the
// Windows ones do not exist for them.
#[cfg(all(windows, not(test)))]
mod windows;
#[cfg(all(windows, not(test)))]
pub(crate) use windows::sampler as windows_sampler;

/// Managed `SafeWindowsFanTemperatureSource.GpuSessionIdleTimeout`: how long
/// a session outlives the last active sample when no sample follows.
pub(crate) const LEASE: Duration = Duration::from_secs(5);
/// Managed `IdleGpuLiveReadingDwell`: how long the samples must have
/// reported D0 before one without a workload reads NVML.
pub(crate) const IDLE_DWELL: Duration = Duration::from_secs(3);
/// Managed `IdleGpuLiveReadingInterval`: how long a sample without a
/// workload reuses the last D0 reading, and so the spacing of its reads.
const IDLE_INTERVAL: Duration = Duration::from_secs(10);
/// Managed's plausible sensor range (`ReadCoreAsync`).
const PLAUSIBLE: std::ops::RangeInclusive<i32> = 10..=125;
/// Managed `NvidiaNvmlTemperatureSession`'s own bound.
const MAXIMUM_SENSOR: u32 = 125;
/// `NVML_TEMPERATURE_GPU`.
const TEMPERATURE_GPU: u32 = 0;

/// The adapter's latest D-state, as managed `FanStopGpuPowerState`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Power {
    Unknown,
    /// D0.
    On,
    /// D3 (no D3cold claim).
    Down,
}

/// The Windows reads that gate NVML. Neither calls an NVIDIA API.
pub(crate) trait Probes {
    /// Managed `WindowsGpuActivitySource.IsActiveAsync`, its sample window
    /// included: whether an NVIDIA workload runs, or None when the counters
    /// are unavailable.
    fn workload(&mut self) -> Option<bool>;
    /// Managed `WindowsNvidiaGpuPowerState.Read`.
    fn power(&mut self) -> Power;
}

/// Managed `WindowsGpuActivitySource.SampleDelayMilliseconds`.
pub(crate) const SAMPLE_WINDOW: Duration = Duration::from_millis(150);
/// The workload window and the D-state read: a session whose lease ends
/// within it ends before a sample starts.
pub(crate) const SAMPLE_BUDGET: Duration = Duration::from_millis(250);
/// The Windows System process, whose NVIDIA copy-engine entries are video
/// memory paging at the adapter's own power transitions, not a workload.
const SYSTEM_PROCESS: i32 = 4;
/// Managed `WindowsGpuProcessActivity.ActiveThresholdPercent`.
const ACTIVE_PERCENT: f64 = 0.1;

/// Managed `WindowsGpuActivitySource.IsActiveAsync` over one fresh query
/// (`open`, managed `Refresh`): the first read primes it and its result is
/// ignored, and the read after `pause` decides. None when the query cannot
/// be opened or that read is unavailable.
pub(crate) fn workload<Q>(
    open: impl FnOnce() -> Option<Q>,
    mut read: impl FnMut(&mut Q) -> Option<BTreeMap<i32, f64>>,
    pause: impl FnOnce(Duration),
) -> Option<bool> {
    let mut query = open()?;
    let _ = read(&mut query);
    pause(SAMPLE_WINDOW);
    let processes = read(&mut query)?;
    Some(
        processes
            .iter()
            .any(|(pid, percent)| *pid != SYSTEM_PROCESS && *percent > ACTIVE_PERCENT),
    )
}

/// `PCI\VEN_10DE&`: the NVIDIA PCI vendor of a display-class instance ID.
const NVIDIA_INSTANCE: &str = r"PCI\VEN_10DE&";
/// `REG_BINARY`.
const BINARY: u32 = 3;
/// `CM_POWER_DATA`: fourteen 32-bit fields, its size first.
pub(crate) const POWER_DATA: usize = 56;

/// One step of a display-class device enumeration.
pub(crate) enum Enumerated {
    /// The enumeration ended (`ERROR_NO_MORE_ITEMS`).
    End,
    /// The enumeration or the device's instance ID failed.
    Failed,
    Device(String),
}

/// Managed `WindowsNvidiaGpuPowerState.Read` over an enumeration of the
/// present display-class devices: the D-state of the one NVIDIA PCI device,
/// or Unknown for none, several, a failed step or a property that is not a
/// complete `CM_POWER_DATA`. `power_data` is the type and bytes of the
/// `SPDRP_DEVICE_POWER_DATA` property of the device `device` returned last.
pub(crate) fn nvidia_power(
    mut device: impl FnMut(u32) -> Enumerated,
    mut power_data: impl FnMut() -> Option<(u32, Vec<u8>)>,
) -> Power {
    let mut power = Power::Unknown;
    let mut matches = 0;
    for index in 0..u32::MAX {
        let instance = match device(index) {
            Enumerated::End if matches == 1 => return power,
            Enumerated::End | Enumerated::Failed => return Power::Unknown,
            Enumerated::Device(instance) => instance,
        };
        let nvidia = instance
            .get(..NVIDIA_INSTANCE.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(NVIDIA_INSTANCE));
        if !nvidia {
            continue;
        }
        matches += 1;
        if matches != 1 {
            return Power::Unknown;
        }
        let Some((kind, data)) = power_data() else {
            return Power::Unknown;
        };
        power = classify_power_data(&data, kind);
    }
    Power::Unknown
}

/// Managed `WindowsNvidiaGpuPowerState.ClassifyPowerData`.
pub(crate) fn classify_power_data(data: &[u8], kind: u32) -> Power {
    let field = |offset: usize| {
        data.get(offset..offset + 4)
            .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    };
    if kind != BINARY || data.len() != POWER_DATA || field(0) != Some(POWER_DATA as u32) {
        return Power::Unknown;
    }
    field(4).map_or(Power::Unknown, classify)
}

/// Managed `WindowsNvidiaGpuPowerState.Classify`: `PowerDeviceD0` and
/// `PowerDeviceD3`; any other state is Unknown.
pub(crate) fn classify(state: u32) -> Power {
    match state {
        1 => Power::On,
        4 => Power::Down,
        _ => Power::Unknown,
    }
}

/// The four NVML calls managed makes, each returning its `nvmlReturn_t`.
pub(crate) trait Nvml {
    fn init(&mut self) -> i32;
    /// `nvmlDeviceGetHandleByIndex_v2`.
    fn device(&mut self, index: u32) -> Result<usize, i32>;
    /// `nvmlDeviceGetTemperature`.
    fn temperature(&mut self, device: usize, sensor: u32) -> Result<u32, i32>;
    fn shutdown(&mut self) -> i32;
}

/// Managed `IGpuTemperatureSession`: a reader whose driver session outlives
/// one read, closed by its owner.
pub(crate) trait TemperatureSession {
    fn try_read(&mut self) -> Option<i32>;
    fn release(&mut self);
}

/// Managed `NvidiaNvmlTemperatureSession`: initializes NVML on the first read
/// and keeps it; a failed handle or temperature call shuts it down.
pub(crate) struct NvmlSession<N: Nvml> {
    nvml: N,
    initialized: bool,
}

impl<N: Nvml> NvmlSession<N> {
    pub(crate) fn new(nvml: N) -> Self {
        Self {
            nvml,
            initialized: false,
        }
    }
}

/// Dropping the session ends it, so no owner can leave NVML started.
impl<N: Nvml> Drop for NvmlSession<N> {
    fn drop(&mut self) {
        self.release();
    }
}

impl<N: Nvml> TemperatureSession for NvmlSession<N> {
    fn try_read(&mut self) -> Option<i32> {
        if !self.initialized {
            if self.nvml.init() != 0 {
                return None;
            }
            self.initialized = true;
        }
        let Ok(device) = self.nvml.device(0) else {
            self.release();
            return None;
        };
        let Ok(celsius) = self.nvml.temperature(device, TEMPERATURE_GPU) else {
            self.release();
            return None;
        };
        // The range check needs no release: the sampler releases every
        // sample without a valid temperature.
        (celsius <= MAXIMUM_SENSOR).then_some(celsius as i32)
    }

    fn release(&mut self) {
        if !self.initialized {
            return;
        }
        self.initialized = false;
        // Managed traces a failed shutdown and changes nothing else.
        let _ = self.nvml.shutdown();
    }
}

/// Which of managed's GPU readers a sample is: `ReadCoreAsync`'s flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Reader {
    /// `renewActiveGpuSession`: a valid reading of an active GPU renews the
    /// session's lease.
    renews: bool,
    /// `sampleIdleGpu`: a D0 GPU without a workload is read at once.
    samples_idle: bool,
    /// `liveReadings`: a D0 GPU without a workload is read once the dwell
    /// has passed, and that reading is reused for the interval.
    live: bool,
}

impl Reader {
    /// `ReadForLiveReadingsAsync`: the Service's reader.
    #[cfg(any(test, feature = "service-live-readings-v1"))]
    pub(crate) const LIVE_READINGS: Self = Self {
        renews: true,
        samples_idle: false,
        live: true,
    };
    /// `ReadAsync`, which leaves an idle GPU unread: the Fan Stop guardian's
    /// reader outside the Custom end mode.
    #[cfg(any(test, feature = "service-fan-stop-guardian-host-v1"))]
    pub(crate) const ORDINARY: Self = Self {
        renews: true,
        samples_idle: false,
        live: false,
    };
    /// `ReadForFanStopAsync`: the guardian's reader in the Custom end mode,
    /// and the Service's automatic Fan Stop sample
    /// (`ReadSource::fan_stop_temperatures`). Its policy needs the
    /// temperature of an awake GPU, not the absence of a workload, and its
    /// samples must not keep the GPU awake.
    #[cfg(any(
        test,
        feature = "service-fan-stop-guardian-host-v1",
        all(
            feature = "service-live-readings-v1",
            feature = "service-fan-stop-guardian-client-v1"
        )
    ))]
    pub(crate) const FAN_STOP: Self = Self {
        renews: false,
        samples_idle: true,
        live: false,
    };
    /// `ReadForFanCurveAsync`: the Service's manual fan curve sample
    /// (`ReadSource::fan_curve_temperatures`). An idle awake GPU is read at
    /// once, and a valid reading of an active GPU renews its session.
    #[cfg(any(feature = "service-fan-curve-v1", feature = "service-cooling-pad-v1"))]
    pub(crate) const FAN_CURVE: Self = Self {
        renews: true,
        samples_idle: true,
        live: false,
    };
}

/// The GPU members of managed `FanTemperatureReadings`. A sample that was
/// cancelled reads as the default, which is not a reading: its caller knows
/// it cancelled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Reading {
    pub(crate) celsius: Option<i32>,
    /// `GpuInactive`: the counters report no workload. Unavailable counters
    /// are neither a workload nor its absence.
    // The Service's live readings publish the temperature alone; only its
    // Fan Stop sample reads the flags.
    #[cfg_attr(
        not(any(
            test,
            feature = "service-fan-stop-guardian-host-v1",
            all(
                feature = "service-live-readings-v1",
                feature = "service-fan-stop-guardian-client-v1"
            )
        )),
        allow(dead_code)
    )]
    pub(crate) inactive: bool,
    /// `GpuPoweredDown`: the adapter reported D3 and the counters report no
    /// workload.
    #[cfg_attr(
        not(any(
            test,
            feature = "service-fan-stop-guardian-host-v1",
            all(
                feature = "service-live-readings-v1",
                feature = "service-fan-stop-guardian-client-v1"
            )
        )),
        allow(dead_code)
    )]
    pub(crate) powered_down: bool,
}

/// What ends a sample before its last step.
pub(crate) trait Cancellation {
    /// Managed's cancellation token. It ends the sample after any step.
    fn cancelled(&self) -> bool;
    /// Nobody waits for the sample any more, or its time ran out. It ends
    /// the sample only before the NVML read: a reading taken after it still
    /// spares the next idle samples their own.
    fn unwanted(&self) -> bool;

    /// Whether a sample that has not read NVML yet stops.
    fn stops_before_read(&self) -> bool {
        self.cancelled() || self.unwanted()
    }
}

/// Managed `SafeWindowsFanTemperatureSource`'s GPU state across samples: the
/// session's lease, the D0 dwell and the last D0 reading.
pub(crate) struct Sampler {
    probes: Box<dyn Probes>,
    session: Box<dyn TemperatureSession>,
    clock: Box<dyn Fn() -> Instant>,
    /// `LEASE`, which tests shorten.
    lease: Duration,
    /// When the last renewing sample ended (`lastGpuReadTimestamp`), while
    /// the session is held (`gpuIdleReleasePending`).
    renewed: Option<Instant>,
    /// When the samples began reporting D0 without a break
    /// (`gpuPoweredOnSinceTimestamp`).
    on_since: Option<Instant>,
    /// The last valid D0 reading and when it was taken, kept only while
    /// every sample since has reported D0 (`lastPoweredOnGpuReading`).
    last_on: Option<(i32, Instant)>,
}

impl Sampler {
    pub(crate) fn new(
        probes: Box<dyn Probes>,
        session: Box<dyn TemperatureSession>,
        clock: Box<dyn Fn() -> Instant>,
    ) -> Self {
        Self {
            probes,
            session,
            clock,
            lease: LEASE,
            renewed: None,
            on_since: None,
            last_on: None,
        }
    }

    /// This sampler with a lease of `lease`, for tests that cannot wait for
    /// `LEASE`.
    #[cfg(test)]
    pub(crate) fn with_lease(self, lease: Duration) -> Self {
        Self { lease, ..self }
    }

    /// One sample of `reader` (`ReadCoreAsync`). `cancel` is checked where
    /// managed checks its token, and an unwanted sample also stops there
    /// until it has started its NVML read: one that stops before the power
    /// read leaves the session as it is, and one that stops after it
    /// releases the session.
    ///
    /// Managed's timer ends a session on time even while a sample reads
    /// Windows state. Here a session whose lease would end within
    /// `SAMPLE_BUDGET` ends before the workload read, and the D-state read
    /// ends one whose lease ran out during the Windows reads, before NVML
    /// is called. So the sampler's own reads keep a session past its lease
    /// only while one Windows read stalls.
    pub(crate) fn read(&mut self, reader: Reader, cancel: &dyn Cancellation) -> Reading {
        self.expire_within(SAMPLE_BUDGET);
        if cancel.stops_before_read() {
            return Reading::default();
        }
        let workload = self.probes.workload();
        if cancel.stops_before_read() {
            return Reading::default();
        }
        let active = workload == Some(true);
        let (celsius, power) = self.gated(active, reader, cancel);
        // A valid temperature of an active GPU keeps the session: a renewing
        // reader renews its lease, and any other only borrows a lease that
        // still runs. Anything else, an idle reading included, ends it.
        if active && celsius.is_some() {
            if reader.renews {
                self.renewed = Some((self.clock)());
            } else if self.remaining_lease().is_none_or(|left| left.is_zero()) {
                self.release();
            }
        } else {
            self.release();
        }
        Reading {
            celsius,
            inactive: workload == Some(false),
            powered_down: power == Power::Down && !active,
        }
    }

    /// The power gate, the idle policy, the read and the recheck: a valid
    /// temperature of a D0 GPU or None, and the D-state the sample ends
    /// with, which a failed recheck leaves Unknown.
    fn gated(
        &mut self,
        active: bool,
        reader: Reader,
        cancel: &dyn Cancellation,
    ) -> (Option<i32>, Power) {
        let power = self.probes.power();
        self.expire();
        if cancel.stops_before_read() {
            return (None, power);
        }
        self.observe(power);
        // D3 or unknown power never opens NVML, even when a workload counter
        // still reports activity.
        if power != Power::On {
            return (None, power);
        }
        if !active {
            // Every sample since this reading has reported D0.
            if reader.live
                && let Some(celsius) = self.recent()
            {
                return (Some(celsius), power);
            }
            // `ReadAsync` leaves an idle GPU unread.
            if !(reader.samples_idle || reader.live && self.dwelled()) {
                return (None, power);
            }
        }
        let celsius = self.session.try_read().filter(|c| PLAUSIBLE.contains(c));
        // The read is made: only managed's token stops the recheck and the
        // reading it keeps.
        if cancel.cancelled() {
            return (None, power);
        }
        let still_on = self.probes.power() == Power::On;
        if !still_on {
            // Managed observes the recheck as Unknown before its next
            // cancellation check.
            self.observe(Power::Unknown);
            return (None, Power::Unknown);
        }
        if cancel.cancelled() {
            return (None, power);
        }
        if let Some(celsius) = celsius {
            self.last_on = Some((celsius, (self.clock)()));
        }
        (celsius, power)
    }

    /// Managed `ObserveGpuPower`: D0 starts the dwell if it is not running;
    /// anything else ends it and drops the reading.
    fn observe(&mut self, power: Power) {
        if power == Power::On {
            self.on_since.get_or_insert_with(|| (self.clock)());
        } else {
            self.on_since = None;
            self.last_on = None;
        }
    }

    /// The last D0 reading, while it is younger than `IDLE_INTERVAL`.
    fn recent(&self) -> Option<i32> {
        let now = (self.clock)();
        self.last_on
            .filter(|(_, at)| now.saturating_duration_since(*at) < IDLE_INTERVAL)
            .map(|(celsius, _)| celsius)
    }

    /// Whether the samples have reported D0 for at least `IDLE_DWELL`.
    fn dwelled(&self) -> bool {
        let now = (self.clock)();
        self.on_since
            .is_some_and(|since| now.saturating_duration_since(since) >= IDLE_DWELL)
    }

    /// How long the held session lasts without another sample, or None.
    pub(crate) fn remaining_lease(&self) -> Option<Duration> {
        self.renewed
            .map(|renewed| (renewed + self.lease).saturating_duration_since((self.clock)()))
    }

    /// Managed `ReleaseIdleGpuSession`: ends a held session whose lease has
    /// run out, and leaves a renewed one.
    pub(crate) fn expire(&mut self) {
        self.expire_within(Duration::ZERO);
    }

    /// Ends a held session whose lease ends within `margin`.
    fn expire_within(&mut self, margin: Duration) {
        if self
            .remaining_lease()
            .is_some_and(|remaining| remaining <= margin)
        {
            self.release();
        }
    }

    /// Managed `ReleaseGpuSession`.
    pub(crate) fn release(&mut self) {
        self.renewed = None;
        self.session.release();
    }
}

/// Builds a worker's sampler on the worker thread, so the Windows and NVML
/// handles never leave it.
pub(crate) type Factory = Box<dyn FnOnce() -> Sampler + Send>;

/// A worker thread's loop over the sampler `factory` builds: `sample` runs
/// for each request, and between requests a held session ends at the end of
/// its lease, as managed's session timer ends it. The loop ends when the
/// requests do; dropping the sampler then ends a held session.
pub(crate) fn serve<R>(
    factory: Factory,
    requests: &Receiver<R>,
    mut sample: impl FnMut(&mut Sampler, R),
) {
    let mut sampler = factory();
    loop {
        let request = match sampler.remaining_lease() {
            Some(remaining) => match requests.recv_timeout(remaining) {
                Ok(request) => request,
                Err(RecvTimeoutError::Timeout) => {
                    sampler.expire();
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            },
            None => match requests.recv() {
                Ok(request) => request,
                Err(_) => break,
            },
        };
        sample(&mut sampler, request);
    }
}

/// The fakes the sampler's tests, the Service worker's and the guardian
/// source's share.
#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod tests;
