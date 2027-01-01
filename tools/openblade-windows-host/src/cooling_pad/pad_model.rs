//! The pad's firmware as its reviewed reports describe it, behind the real
//! `Exchange` and `Device`, with faults placed at an exact command. Tests
//! only; no other module fakes a pad.
use super::{
    Cancel, Fault,
    device::Device,
    documents::Ownership,
    runtime::{
        Authority, Connection, MirrorFrame, OutsidePolicy, ProfileIntent, Provider, Runtime,
        SECOND, Shared, Status,
    },
    session::{End, Exchange, FeatureIo, Guard, REPORT},
    store::{Files, MAXIMUM_BYTES, Store},
};
use openblade_domain::{cooling_pad::Settings, fan_curve::Temperatures};
use openblade_protocol::RazerReport;
use std::{
    collections::BTreeMap,
    io,
    rc::Rc,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

pub(crate) const IDENTITY: &str =
    "00112233445566778899AABBCCDDEEFF00112233445566778899AABBCCDDEEFF";
pub(crate) const USER: &str = "S-1-5-21-1-2-3-1001";
pub(crate) const OTHER: &str = "S-1-5-21-1-2-3-1002";

/// What goes wrong at one command.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Trouble {
    /// Windows refuses the set at once; the pad never has it.
    SetRefused,
    /// The set reaches the pad, but its completion does not come back.
    SetLost,
    /// The get does not complete in time.
    GetLost,
    /// The pad answers with a failure status.
    Rejected,
    /// The set completes and the pad ignores it.
    Ignored,
}

type Code = (u8, u8);
type Hook = Box<dyn FnMut(Code) + Send>;

/// The pad's state and its observers.
pub(crate) struct Pad {
    /// 0D/90 for each owner: preset and speed.
    pub(crate) fans: [[u8; 2]; 2],
    /// 0D/81.
    pub(crate) speed: u8,
    pub(crate) mode: u8,
    pub(crate) brightness: u8,
    /// Profiles 0 and 1: effect, flags, rate, count and two colors.
    pub(crate) effects: [[u8; 10]; 2],
    pub(crate) frame: Option<[u8; 54]>,
    pub(crate) connection: Connection,
    pub(crate) identity: String,
    pub(crate) guard: Guard,
    /// `open` finds the pad's port unavailable.
    pub(crate) unavailable: bool,
    pub(crate) opened: usize,
    /// Every setter that reached the pad, in order.
    pub(crate) writes: Vec<Code>,
    pub(crate) commands: usize,
    troubles: Vec<(Code, usize, Trouble)>,
    /// Runs as each set arrives, before it takes effect.
    pub(crate) hook: Option<Hook>,
    reply: Vec<u8>,
    answer: Option<Trouble>,
}

impl Default for Pad {
    fn default() -> Self {
        Self {
            // Firmware's own Performance and Synapse's Medium at 1500 RPM.
            fans: [[5, 0], [1, 30]],
            speed: 28,
            mode: 0,
            brightness: 128,
            effects: [
                [1, 0, 0, 1, 9, 8, 7, 0, 0, 0],
                [4, 1, 40, 0, 0, 0, 0, 0, 0, 0],
            ],
            frame: None,
            connection: Connection::PresentExact,
            identity: IDENTITY.to_owned(),
            guard: Guard::Clear,
            unavailable: false,
            opened: 0,
            writes: Vec::new(),
            commands: 0,
            troubles: Vec::new(),
            hook: None,
            reply: Vec::new(),
            answer: None,
        }
    }
}

impl Pad {
    /// Places `trouble` at the command after `skip` more of the same.
    pub(crate) fn fail(&mut self, code: Code, skip: usize, trouble: Trouble) {
        self.troubles.push((code, skip, trouble));
    }

    fn trouble(&mut self, code: Code) -> Option<Trouble> {
        let at = self.troubles.iter().position(|(at, ..)| *at == code)?;
        if self.troubles[at].1 > 0 {
            self.troubles[at].1 -= 1;
            return None;
        }
        Some(self.troubles.remove(at).2)
    }

    /// What the pad is set to, without its ramping speed. A color slot past an
    /// effect's count keeps earlier bytes that are not part of the effect.
    pub(crate) fn configuration(&self) -> ([[u8; 2]; 2], u8, u8, [[u8; 10]; 2]) {
        let effects = self.effects.map(|mut effect| {
            let end = 4 + 3 * usize::from(effect[3]);
            effect[end..].fill(0);
            effect
        });
        (self.fans, self.mode, self.brightness, effects)
    }

    fn arrive(&mut self, report: &RazerReport) -> End<()> {
        let wire = report.encode();
        let code = (wire[6], wire[7]);
        self.commands += 1;
        let trouble = self.trouble(code);
        if trouble == Some(Trouble::SetRefused) {
            return End::Failed {
                pending: false,
                error: Some(31),
            };
        }
        let payload = &wire[8..8 + usize::from(wire[5])];
        self.reply = payload.to_vec();
        self.answer = trouble;
        if code.1 & 0x80 == 0 {
            self.writes.push(code);
        }
        if !matches!(trouble, Some(Trouble::Ignored | Trouble::Rejected)) {
            self.run(code, payload);
        }
        if trouble == Some(Trouble::SetLost) {
            End::Expired
        } else {
            End::Done(())
        }
    }

    fn run(&mut self, code: Code, payload: &[u8]) {
        let effect = |stored: &[u8; 10]| {
            let mut reply = vec![0, 0, stored[0], stored[1], stored[2], stored[3]];
            reply.extend(&stored[4..]);
            reply
        };
        match code {
            (0x0D, 0x90) => {
                let [preset, speed] = self.fans[usize::from(payload[0])];
                self.reply = vec![payload[0], preset];
                if preset < 3 {
                    self.reply.push(speed);
                }
            }
            (0x0D, 0x81) => self.reply = vec![1, 5, self.speed],
            (0x00, 0x84) => self.reply = vec![self.mode, 0],
            (0x0F, 0x80) => self.reply = vec![0, 0, 0, 1, 18],
            (0x0F, 0x84) => self.reply = vec![1, payload[1], self.brightness],
            (0x0F, 0x82) => self.reply = effect(&self.effects[usize::from(payload[0])]),
            (0x0D, 0x10) => {
                self.fans[usize::from(payload[0])] = [payload[1], payload[2]];
                if payload[1] < 3 {
                    self.speed = payload[2];
                }
            }
            (0x0D, 0x01) => self.speed = payload[2],
            (0x00, 0x04) => self.mode = payload[0],
            (0x0F, 0x04) => self.brightness = payload[2],
            (0x0F, 0x02) => {
                let stored = &mut self.effects[usize::from(payload[0])];
                stored[0] = payload[2];
                if payload[2] != 8 {
                    stored[1..4].copy_from_slice(&payload[3..6]);
                    stored[4..4 + payload.len() - 6].copy_from_slice(&payload[6..]);
                }
            }
            (0x0F, 0x03) => self.frame = Some(payload[5..].try_into().unwrap()),
            other => panic!("the pad has no command {other:02X?}"),
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Handle(Arc<Mutex<Pad>>);

impl Handle {
    pub(crate) fn pad(&self) -> MutexGuard<'_, Pad> {
        self.0.lock().unwrap()
    }

    pub(crate) fn exchange(&self) -> Exchange<Io, Box<dyn FnMut() -> Guard>> {
        let pad = self.clone();
        let io = Io {
            pad: self.clone(),
            request: RazerReport::create(1, 0, 0, &[]).unwrap(),
        };
        Exchange::new(io, Box::new(move || pad.pad().guard))
    }

    pub(crate) fn device(&self) -> Device<Exchange<Io, Box<dyn FnMut() -> Guard>>> {
        let identity = self.pad().identity.clone();
        Device::new(self.exchange(), identity)
    }
}

pub(crate) struct Io {
    pad: Handle,
    request: RazerReport,
}

impl FeatureIo for Io {
    fn set(&mut self, report: &RazerReport, _: Instant) -> End<()> {
        self.request = report.clone();
        // The hook may revoke control or look at the pad.
        let hook = self.pad.pad().hook.take();
        if let Some(mut hook) = hook {
            let wire = report.encode();
            hook((wire[6], wire[7]));
            self.pad.pad().hook = Some(hook);
        }
        self.pad.pad().arrive(report)
    }

    fn get(&mut self, _: Instant) -> End<(usize, [u8; REPORT])> {
        let pad = self.pad.pad();
        if pad.answer == Some(Trouble::GetLost) {
            return End::Expired;
        }
        let mut reply = [0; REPORT];
        let wire = self.request.encode();
        let request = RazerReport::create(wire[1], wire[6], wire[7], &pad.reply).unwrap();
        reply[1..].copy_from_slice(&request.encode());
        reply[1] = if pad.answer == Some(Trouble::Rejected) {
            3
        } else {
            2
        };
        End::Done((REPORT, reply))
    }

    fn settle(&mut self, _: Duration) {}
}

impl Provider for Handle {
    type Session = Exchange<Io, Box<dyn FnMut() -> Guard>>;

    fn open(&mut self, cancel: &Cancel) -> Result<Option<Device<Self::Session>>, Fault> {
        cancel.check()?;
        let mut pad = self.pad();
        if pad.unavailable || pad.connection != Connection::PresentExact {
            return Ok(None);
        }
        pad.opened += 1;
        drop(pad);
        Ok(Some(self.device()))
    }

    fn observe(&mut self) -> Connection {
        self.pad().connection
    }
}

/// The protected directory in memory, with failures by file name.
#[derive(Clone, Default)]
pub(crate) struct Disk(Arc<Mutex<DiskState>>);

#[derive(Default)]
pub(crate) struct DiskState {
    pub(crate) files: BTreeMap<String, Vec<u8>>,
    pub(crate) refuse_writes: Option<&'static str>,
    pub(crate) refuse_reads: Option<&'static str>,
    /// Every completed write and delete, in order.
    pub(crate) changes: Vec<String>,
}

impl Disk {
    pub(crate) fn state(&self) -> MutexGuard<'_, DiskState> {
        self.0.lock().unwrap()
    }

    /// Whether a runtime still holds these files.
    pub(crate) fn shared(&self) -> bool {
        Arc::strong_count(&self.0) > 1
    }

    pub(crate) fn has(&self, start: &str) -> bool {
        self.state()
            .files
            .keys()
            .any(|name| name.starts_with(start))
    }

    pub(crate) fn ownership(&self) -> Option<Ownership> {
        Store::new(Box::new(self.clone()))
            .load_ownership(&Cancel::default())
            .unwrap()
    }
}

fn refused(names: Option<&str>, name: &str) -> io::Result<()> {
    if names.is_some_and(|start| name.starts_with(start)) {
        Err(io::Error::other("the disk is unavailable"))
    } else {
        Ok(())
    }
}

impl Files for Disk {
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        let state = self.state();
        refused(state.refuse_reads, name)?;
        Ok(state
            .files
            .get(name)
            .map(|bytes| bytes[..bytes.len().min(MAXIMUM_BYTES + 1)].to_vec()))
    }

    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let mut state = self.state();
        refused(state.refuse_writes, name)?;
        state.changes.push(format!("+{name}"));
        state.files.insert(name.to_owned(), bytes.to_vec());
        Ok(())
    }

    fn delete(&self, name: &str) -> io::Result<()> {
        let mut state = self.state();
        refused(state.refuse_writes, name)?;
        state.changes.push(format!("-{name}"));
        state.files.remove(name);
        Ok(())
    }
}

/// One Service's pad control over a model pad and disk that outlive it.
pub(crate) struct Bench {
    pub(crate) pad: Handle,
    pub(crate) disk: Disk,
    pub(crate) shared: Arc<Shared>,
    pub(crate) runtime: Runtime<Handle>,
    pub(crate) world: Arc<World>,
}

/// What the runtime observes besides the pad.
pub(crate) struct World {
    state: Mutex<WorldState>,
}

pub(crate) struct WorldState {
    pub(crate) now: i64,
    pub(crate) readings: Temperatures,
    pub(crate) asked: Vec<(bool, bool)>,
    pub(crate) frame: Option<(u64, [u8; 3])>,
    /// The fresh write admission.
    pub(crate) admitted: bool,
    /// The session and power conditions control keeps running under.
    pub(crate) continued: bool,
}

impl World {
    pub(crate) fn state(&self) -> MutexGuard<'_, WorldState> {
        self.state.lock().unwrap()
    }
}

pub(crate) const RESTORE: OutsidePolicy = OutsidePolicy {
    restore: true,
    restore_lighting: true,
};
pub(crate) const RESTORE_FAN: OutsidePolicy = OutsidePolicy {
    restore: true,
    restore_lighting: false,
};
pub(crate) const NOTIFY: OutsidePolicy = OutsidePolicy {
    restore: false,
    restore_lighting: true,
};

impl Bench {
    pub(crate) fn new() -> Self {
        Self::over(Handle::default(), Disk::default())
    }

    /// A Service starting over the pad and files of an earlier one.
    pub(crate) fn over(pad: Handle, disk: Disk) -> Self {
        let world = Arc::new(World {
            state: Mutex::new(WorldState {
                now: 1_000 * SECOND,
                readings: Temperatures {
                    cpu: Some(60),
                    gpu: Some(60),
                    ..Temperatures::default()
                },
                asked: Vec::new(),
                frame: None,
                admitted: true,
                continued: true,
            }),
        });
        let shared = Arc::<Shared>::default();
        let (clock, readings, frames) = (world.clone(), world.clone(), world.clone());
        let runtime = Runtime::new(
            pad.clone(),
            Store::new(Box::new(disk.clone())),
            Box::new(move |cpu, gpu, _| {
                let mut state = readings.state();
                state.asked.push((cpu, gpu));
                Temperatures {
                    cpu: state.readings.cpu.filter(|_| cpu),
                    gpu: state.readings.gpu.filter(|_| gpu),
                    ..state.readings
                }
            }),
            Box::new(move || {
                let (sequence, color) = frames.state().frame?;
                Some(MirrorFrame {
                    sequence,
                    colors: [color; 18],
                })
            }),
            Rc::new(move || clock.state().now),
            shared.clone(),
        );
        Self {
            pad,
            disk,
            shared,
            runtime,
            world,
        }
    }

    /// The same machine after the Service ends without a handback.
    pub(crate) fn crash(self) -> Self {
        Self::over(self.pad, self.disk)
    }

    pub(crate) fn admission(&self) -> impl Fn() -> bool + use<> {
        let world = self.world.clone();
        move || world.state().admitted
    }

    pub(crate) fn continued(&self) -> Authority {
        let world = self.world.clone();
        Arc::new(move || world.state().continued)
    }

    pub(crate) fn pass(&self, seconds: i64) {
        self.world.state().now += seconds * SECOND;
    }

    pub(crate) fn status(&self) -> Status {
        self.shared.status()
    }

    pub(crate) fn sign_in(&mut self, user: &str) {
        self.runtime.set_user(user, &Cancel::default()).unwrap();
    }

    pub(crate) fn apply(&mut self, settings: &Settings) -> super::runtime::Reply {
        self.apply_during(settings, None)
    }

    pub(crate) fn apply_during(
        &mut self,
        settings: &Settings,
        profile: Option<ProfileIntent>,
    ) -> super::runtime::Reply {
        let (admission, continued) = (self.admission(), self.continued());
        self.runtime
            .apply(
                settings.clone(),
                &admission,
                continued,
                profile,
                &Cancel::default(),
            )
            .unwrap()
    }

    pub(crate) fn release(&mut self, user_requested: bool) -> super::runtime::Reply {
        let admission = self.admission();
        self.runtime
            .release(&admission, user_requested, &Cancel::default())
            .unwrap()
    }

    pub(crate) fn read(&mut self) -> super::runtime::Reply {
        self.runtime.read(&Cancel::default()).unwrap()
    }

    /// The tick's first half.
    pub(crate) fn maintain(&mut self, policy: OutsidePolicy) {
        let admission = self.admission();
        self.runtime
            .maintain(&admission, policy, &Cancel::default())
            .unwrap();
    }

    /// The tick's second half.
    pub(crate) fn follow(&mut self, profile: Option<ProfileIntent>) {
        let (admission, continued) = (self.admission(), self.continued());
        self.runtime
            .follow(USER, profile, &admission, &continued, &Cancel::default())
            .unwrap();
    }

    /// One whole tick after `seconds`, on mains power without a profile's own
    /// settings.
    pub(crate) fn tick(&mut self, seconds: i64) {
        self.pass(seconds);
        self.maintain(RESTORE);
        self.follow(Some(plugged_in(None)));
    }

    /// The setters that reached the pad since the last call.
    pub(crate) fn writes(&self) -> Vec<Code> {
        std::mem::take(&mut self.pad.pad().writes)
    }
}

pub(crate) fn plugged_in(settings: Option<Settings>) -> ProfileIntent {
    ProfileIntent {
        source: openblade_domain::profile_set::PowerSource::PluggedIn,
        settings,
    }
}
