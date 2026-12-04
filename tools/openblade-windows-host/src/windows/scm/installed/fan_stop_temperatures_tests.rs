//! The automatic Fan Stop sample on the installed read source
//! (`ReadSource::fan_stop_temperatures`): both temperature workers, the GPU's
//! Fan Stop reader, the sample's own time and the refusal of a busy worker,
//! with no HID traffic.
use super::cpu_temperature::fake::{Children, child, serving_host};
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
/// managed's source would queue it. The GPU is asked first, and its sample,
/// abandoned when the CPU reader refuses, ends before NVML.
#[tokio::test]
async fn a_busy_worker_refuses_the_sample() {
    // The GPU worker busy.
    let (hold, release, entries) = Hold::new();
    let factory = Gpu {
        active: true,
        power: Power::On,
        hold: Some(hold),
    }
    .factory(&FakeNvml::new(52));
    let (source, _) = read_source(factory, serving_host(vec![47_000]));
    let running = source.gpu.request(deadline()).unwrap();
    entries.recv_timeout(Duration::from_secs(5)).unwrap();
    let waiting = source.gpu.request(deadline()).unwrap();
    assert!(source.fan_stop_temperatures(Instant::now()).is_none());
    drop((release, running, waiting));

    // The CPU reader busy. The workload read holds until the refusal has
    // returned, so the abandoned GPU sample cannot reach NVML before it.
    let (hold, release, _) = Hold::new();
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
    let running = source.cpu.request(deadline()).unwrap();
    assert_eq!(helper.request().await, Some(1));
    let waiting = source.cpu.request(deadline()).unwrap();
    assert!(source.fan_stop_temperatures(Instant::now()).is_none());
    drop((running, waiting));
    // The abandoned GPU sample stops before or right after its workload
    // read, so the next sample is the first to call NVML.
    drop(release);
    let live = loop {
        if let Some(live) = source.gpu.request(deadline()) {
            break live;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    };
    assert_eq!(live.temperature().await, Some(52));
    assert_eq!(nvml.calls(), calls(&[&["init"], &READ]));
}

/// Both samples are bounded by managed's 2 s sample age from the monitor's
/// start, not by an observation's reply reserve: a sample still running
/// then yields nothing exactly at that bound, and a sample asked for once
/// the bound has passed is refused.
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
    let sample = source.fan_stop_temperatures(started).unwrap();
    assert_eq!(sample.await, None);
    assert_eq!(started.elapsed(), FAN_STOP_SAMPLE_AGE);
    assert!(source.fan_stop_temperatures(started).is_none());
    drop(release);
}
