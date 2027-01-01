//! The worker's progress record (managed `SnapTapWorkerProgress`):
//! diagnostics only, naming the step a stalled worker was in.
//!
//! The worker may not log from its input thread, and a killed worker cannot
//! log at all, so it records its current step in memory the supervisor
//! shares, with no I/O; the supervisor reads it when a heartbeat times out.
//! Fields may tear across a concurrent read, so nothing may gate on them.
//! The layout is managed's: stage index (i32) at 0, hooks set (i32) at 4,
//! stage start (i64 ms) at 8, last admission (i64 ms) at 16, slowest stage
//! (i32) at 24 and slowest duration (i64 ms) at 32, 40 bytes in all. The
//! clock is the caller's monotonic milliseconds.
use std::fmt;

/// Managed `Stages`; index zero is no stage.
pub const STAGES: [&str; 11] = [
    "None",
    "WaitingForRelease",
    "BaselineRead",
    "BaselineValidation",
    "HookMutation",
    "HookReadback",
    "OwnershipRecord",
    "Subscription",
    "SubscriptionReadback",
    "InputLoop",
    "Cleanup",
];

pub const SIZE: usize = 40;
const STAGE: usize = 0;
const HOOKS: usize = 4;
const STARTED: usize = 8;
const ADMISSION: usize = 16;
const SLOWEST_STAGE: usize = 24;
const SLOWEST: usize = 32;

/// The shared bytes (a mapped view in production).
pub trait Region {
    fn read_i32(&self, offset: usize) -> i32;
    fn read_i64(&self, offset: usize) -> i64;
    fn write_i32(&mut self, offset: usize, value: i32);
    fn write_i64(&mut self, offset: usize, value: i64);
}

impl Region for [u8; SIZE] {
    fn read_i32(&self, offset: usize) -> i32 {
        i32::from_le_bytes(self[offset..offset + 4].try_into().unwrap_or_default())
    }

    fn read_i64(&self, offset: usize) -> i64 {
        i64::from_le_bytes(self[offset..offset + 8].try_into().unwrap_or_default())
    }

    fn write_i32(&mut self, offset: usize, value: i32) {
        self[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn write_i64(&mut self, offset: usize, value: i64) {
        self[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }
}

/// Managed `Snapshot`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Snapshot {
    pub stage: &'static str,
    pub stage_elapsed_ms: i64,
    pub hooks_set: i32,
    pub last_admission_ms: i64,
    pub slowest_stage: &'static str,
    pub slowest_ms: i64,
}

impl fmt::Display for Snapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "WorkerStage={}; StageElapsedMs={}; HooksSet={}; LastAdmissionMs={}; SlowestStage={}; SlowestMs={}",
            self.stage,
            self.stage_elapsed_ms,
            self.hooks_set,
            self.last_admission_ms,
            self.slowest_stage,
            self.slowest_ms
        )
    }
}

fn stage_name(index: i32) -> &'static str {
    usize::try_from(index)
        .ok()
        .filter(|index| *index > 0)
        .and_then(|index| STAGES.get(index))
        .copied()
        .unwrap_or(STAGES[0])
}

/// Managed `SnapTapWorkerProgress` over one region.
pub struct Progress<R> {
    region: R,
}

impl<R: Region> Progress<R> {
    pub fn new(region: R) -> Self {
        Self { region }
    }

    pub fn region(&self) -> &R {
        &self.region
    }

    pub fn reset(&mut self) {
        for offset in (0..SIZE).step_by(8) {
            self.region.write_i64(offset, 0);
        }
    }

    /// Enters a named stage; an unknown name, or none, leaves the record.
    /// The stage it leaves becomes the slowest when it took longest.
    pub fn enter(&mut self, stage: &str, now_ms: i64) {
        let Some(index) = STAGES
            .iter()
            .position(|name| *name == stage)
            .filter(|i| *i > 0)
        else {
            return;
        };
        let previous = self.region.read_i32(STAGE);
        if previous > 0 {
            let elapsed = now_ms - self.region.read_i64(STARTED);
            if elapsed > self.region.read_i64(SLOWEST) {
                self.region.write_i64(SLOWEST, elapsed);
                self.region.write_i32(SLOWEST_STAGE, previous);
            }
        }
        self.region.write_i64(STARTED, now_ms);
        self.region.write_i32(STAGE, index as i32);
    }

    pub fn hooks_set(&mut self, count: i32) {
        self.region.write_i32(HOOKS, count);
    }

    /// How long the last per-mutation admission took.
    pub fn admission(&mut self, elapsed_ms: i64) {
        self.region.write_i64(ADMISSION, elapsed_ms);
    }

    pub fn read(&self, now_ms: i64) -> Snapshot {
        let stage = self.region.read_i32(STAGE);
        Snapshot {
            stage: stage_name(stage),
            stage_elapsed_ms: if stage > 0 {
                now_ms - self.region.read_i64(STARTED)
            } else {
                0
            },
            hooks_set: self.region.read_i32(HOOKS),
            last_admission_ms: self.region.read_i64(ADMISSION),
            slowest_stage: stage_name(self.region.read_i32(SLOWEST_STAGE)),
            slowest_ms: self.region.read_i64(SLOWEST),
        }
    }
}
