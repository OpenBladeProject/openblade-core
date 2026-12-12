//! The automatic Fan Stop sample on the installed read source
//! (`ReadSource::fan_stop_temperatures`): both temperature workers, the GPU's
//! Fan Stop reader, the sample's own time, a busy worker's refusal and a
//! dropped sample, with no HID traffic.
use super::cpu_temperature::fake::{Children, READY, VALUE, child, serving_host};
use super::driver_mode_rig::Custody;
use super::*;
use crate::discovery::performance::fan_rpm_tests::{FanIo, fan_io_worker};
use crate::gpu_sampler::{
    Factory, NvmlSession, Power, Probes, Sampler,
    fake::{FakeNvml, Hold, READ, calls},
};
use openblade_domain::fan_stop::{sampler::Reading, thermal};
use std::time::Duration;

/// A GPU in one D-state, idle or with a workload. `hold`, when set, blocks
/// each workload read.
struct Gpu {
    active: bool,
    power: Power,
    hold: Option<Hold>,
}

impl Probes for Gpu {
    fn workload(&mut self) -> Option<bool> {
        if let Some(hold) = &self.hold {
            hold.wait();
        }
        Some(self.active)
    }

    fn power(&mut self) -> Power {
        self.power
    }
}

impl Gpu {
    /// A sampler over this GPU and `nvml`, which reads 52 C.
    fn factory(self, nvml: &FakeNvml) -> Factory {
        let nvml = nvml.clone();
        Box::new(move || {
            Sampler::new(
                Box::new(self),
                Box::new(NvmlSession::new(nvml)),
                Box::new(std::time::Instant::now),
            )
        })
    }
}

/// A source over these workers and a fan controller that records every
/// HID exchange.
fn read_source(gpu: Factory, cpu: cpu_temperature::Host) -> (ReadSource, Arc<FanIo>) {
    let io = FanIo::new([0x20, 0x1e]);
    let device = io.clone();
    let source = ReadSource::compose(Arc::new(Custody::new()), move |lease| {
        fan_io_worker(device, move || lease.authorize())
    })
    .with_gpu_for_tests(gpu)
    .with_cpu_for_tests(cpu);
    (source, io)
}

/// The deadline of an observation that has 2 s left.
fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(2)
}

/// The reading the cool predicate takes, with neither worker's value judged
/// on the way: an idle D0 GPU is read on the first sample, which a
/// live-readings reader would leave unread until its dwell, and an active
/// one's session ends with the sample, which no renewing reader would do. A
/// powered-down GPU is the flag without a temperature. None of it sends a
/// HID report.
#[tokio::test]
async fn a_sample_reads_both_workers_with_the_fan_stop_reader() {
    let cases = [
        (
            false,
            Power::On,
            Some(52),
            calls(&[&["init"], &READ, &["shutdown"]]),
        ),
        (
            true,
            Power::On,
            Some(52),
            calls(&[&["init"], &READ, &["shutdown"]]),
        ),
        (false, Power::Down, None, vec![]),
    ];
    for (active, power, gpu, nvml_calls) in cases {
        let nvml = FakeNvml::new(52);
        let factory = Gpu {
            active,
            power,
            hold: None,
        }
        .factory(&nvml);
        let (source, io) = read_source(factory, serving_host(vec![47_000]));
        let reading = source.fan_stop_temperatures(Instant::now()).unwrap().await;
        let expected = Reading {
            cpu: Some(47),
            gpu,
            gpu_inactive: !active,
            gpu_powered_down: power == Power::Down,
        };
        assert_eq!(reading, Some(expected), "{active} {power:?}");
        assert_eq!(nvml.calls(), nvml_calls, "{active} {power:?}");
        assert!(io.sent.lock().unwrap().is_empty());
        assert!(thermal::is_valid_sample(&thermal::Sample {
            cpu: expected.cpu,
            gpu: expected.gpu,
            gpu_inactive: expected.gpu_inactive,
            gpu_powered_down: expected.gpu_powered_down,
            age: 0,
            canceled: false,
        }));
    }
}

/// A worker with a sample running and another waiting refuses the sample;
/// managed's source would queue it. The refusal queues nothing on either
/// worker: the other one still takes a live request in its one waiting
/// place at once, and a GPU never asked makes no NVML call.
#[tokio::test]
async fn a_refusal_queues_nothing_on_either_worker() {
    // The GPU worker busy, the CPU reader with a sample running.
    let (hold, release, entries) = Hold::new();
    let factory = Gpu {
        active: true,
        power: Power::On,
        hold: Some(hold),
    }
    .factory(&FakeNvml::new(52));
    let children = Children::default();
    let (attached, mut helper) = child();
    children.push(Ok(attached));
    let (source, _) = read_source(factory, children.host());
    let gpu_running = source.gpu.request(deadline()).unwrap();
    entries.recv_timeout(Duration::from_secs(5)).unwrap();
    let gpu_waiting = source.gpu.request(deadline()).unwrap();
    let cpu_running = source.cpu.request(deadline()).unwrap();
    assert_eq!(helper.request().await, Some(1));
    assert!(source.fan_stop_temperatures(Instant::now()).is_none());
    assert!(source.cpu.request(deadline()).is_some());
    drop((release, gpu_running, gpu_waiting, cpu_running));

    // The CPU reader busy, the GPU worker with a sample running.
    let (hold, release, entries) = Hold::new();
    let nvml = FakeNvml::new(52);
    let factory = Gpu {
        active: true,
        power: Power::On,
        hold: Some(hold),
    }
    .factory(&nvml);
    let children = Children::default();
    let (attached, mut helper) = child();
    children.push(Ok(attached));
    let (source, _) = read_source(factory, children.host());
    let gpu_running = source.gpu.request(deadline()).unwrap();
    entries.recv_timeout(Duration::from_secs(5)).unwrap();
    let cpu_running = source.cpu.request(deadline()).unwrap();
    assert_eq!(helper.request().await, Some(1));
    let cpu_waiting = source.cpu.request(deadline()).unwrap();
    assert!(source.fan_stop_temperatures(Instant::now()).is_none());
    let gpu_waiting = source.gpu.request(deadline()).unwrap();
    drop((release, cpu_running, cpu_waiting));
    assert_eq!(gpu_running.temperature().await, Some(52));
    assert_eq!(gpu_waiting.temperature().await, Some(52));
    assert_eq!(nvml.calls(), calls(&[&["init"], &READ, &READ]));
}

/// Both samples are bounded by managed's 2 s sample age from the monitor's
/// start, taken before the call, not by an observation's reply reserve: a
/// sample still running then yields nothing exactly at that bound, and a
/// sample asked for once the bound has passed is refused.
#[tokio::test(start_paused = true)]
async fn the_sample_ends_at_its_age_bound_from_its_start() {
    assert_eq!(FAN_STOP_SAMPLE_AGE, Duration::from_secs(2));
    let (hold, release, _) = Hold::new();
    let factory = Gpu {
        active: true,
        power: Power::On,
        hold: Some(hold),
    }
    .factory(&FakeNvml::new(52));
    let (source, _) = read_source(factory, serving_host(vec![47_000]));
    let started = Instant::now();
    tokio::time::advance(Duration::from_millis(500)).await;
    let sample = source.fan_stop_temperatures(started).unwrap();
    assert_eq!(sample.await, None);
    assert_eq!(started.elapsed(), FAN_STOP_SAMPLE_AGE);
    assert!(source.fan_stop_temperatures(started).is_none());
    drop(release);
}

/// Waits in real time until the GPU worker has ended its idle sample's
/// session, then a little longer for its reply.
fn wait_for_gpu_sample(nvml: &FakeNvml) {
    let real = std::time::Instant::now();
    while !nvml.calls().iter().any(|call| call == "shutdown") {
        assert!(real.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(1));
    }
    std::thread::sleep(Duration::from_millis(50));
}

/// The CPU half keeps the whole sample age, not an observation's reply
/// reserve: queued behind a running live sample, it answers 1.7 s after
/// the monitor's start and the reading is returned.
#[tokio::test(start_paused = true)]
async fn the_cpu_half_has_the_whole_sample_age() {
    let nvml = FakeNvml::new(52);
    let factory = Gpu {
        active: false,
        power: Power::On,
        hold: None,
    }
    .factory(&nvml);
    let children = Children::default();
    let (attached, mut helper) = child();
    children.push(Ok(attached));
    let (source, _) = read_source(factory, children.host());
    // The helper's Ready exchange and a first reading.
    let first = source.cpu.request(deadline()).unwrap();
    assert_eq!(helper.answer(READY, 0).await, 1);
    assert_eq!(helper.answer(VALUE, 50_000).await, 2);
    assert_eq!(first.temperature().await, Some(50));
    let running = source.cpu.request(deadline()).unwrap();
    assert_eq!(helper.request().await, Some(3));
    let started = Instant::now();
    let sample = source.fan_stop_temperatures(started).unwrap();
    wait_for_gpu_sample(&nvml);
    let (reading, ()) = tokio::join!(sample, async {
        tokio::time::sleep(Duration::from_millis(900)).await;
        helper.reply(3, VALUE, 51_000).await;
        let sequence = helper.request().await.unwrap();
        tokio::time::sleep(Duration::from_millis(800)).await;
        helper.reply(sequence, VALUE, 47_000).await;
    });
    assert_eq!(
        reading,
        Some(Reading {
            cpu: Some(47),
            gpu: Some(52),
            gpu_inactive: true,
            gpu_powered_down: false,
        })
    );
    assert_eq!(started.elapsed(), Duration::from_millis(1700));
    drop(running);
}

/// Both samples answered in time, but the future is first polled after the
/// bound: it yields nothing, as managed's sample is cancelled once its
/// linked token has fired.
#[tokio::test(start_paused = true)]
async fn a_sample_read_only_after_its_bound_yields_nothing() {
    let nvml = FakeNvml::new(52);
    let factory = Gpu {
        active: false,
        power: Power::On,
        hold: None,
    }
    .factory(&nvml);
    let (source, _) = read_source(factory, serving_host(vec![47_000]));
    let started = Instant::now();
    let sample = source.fan_stop_temperatures(started).unwrap();
    wait_for_gpu_sample(&nvml);
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
    tokio::time::advance(FAN_STOP_SAMPLE_AGE + Duration::from_secs(3)).await;
    assert_eq!(sample.await, None);
}

/// A sample dropped mid-flight, as a dropped monitor run, leaves both
/// workers usable: the next sample is taken at once, the abandoned GPU
/// sample makes no NVML call, the CPU helper stays healthy and nothing is
/// sent over HID.
#[tokio::test]
async fn dropping_a_sample_mid_flight_leaves_both_workers_usable() {
    let (hold, release, entries) = Hold::new();
    let nvml = FakeNvml::new(52);
    let factory = Gpu {
        active: false,
        power: Power::On,
        hold: Some(hold),
    }
    .factory(&nvml);
    let children = Children::default();
    let (attached, mut helper) = child();
    children.push(Ok(attached));
    let (source, io) = read_source(factory, children.host());
    let sample = source.fan_stop_temperatures(Instant::now()).unwrap();
    entries.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(helper.request().await, Some(1));
    drop(sample);
    let second = source.fan_stop_temperatures(Instant::now()).unwrap();
    assert!(source.fan_stop_temperatures(Instant::now()).is_none());
    helper.reply(1, READY, 0).await;
    assert_eq!(helper.answer(VALUE, 40_000).await, 2);
    let (reading, sequence) = tokio::join!(second, async {
        drop(release);
        helper.answer(VALUE, 47_000).await
    });
    assert_eq!(sequence, 3);
    assert_eq!(
        reading,
        Some(Reading {
            cpu: Some(47),
            gpu: Some(52),
            gpu_inactive: true,
            gpu_powered_down: false,
        })
    );
    assert_eq!(nvml.calls(), calls(&[&["init"], &READ, &["shutdown"]]));
    assert!(!helper.stop_requested());
    assert!(io.sent.lock().unwrap().is_empty());
}
