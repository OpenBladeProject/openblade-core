//! Typed access to one exact pad, C# `SourceBackedCoolingPadDevice`: the
//! configuration read, the fan and lighting writes with their independent
//! readback, the mirror frame, and the restoration of a saved baseline.
//!
//! After an uncertain write the device refuses every further command; only a
//! newly opened session, whose first use is a read, can continue.
use super::{
    Cancel, Fault,
    documents::DeviceSnapshot,
    session::{Kind, Session},
};
use openblade_domain::cooling_pad::{FanMode, LightingMode, Settings};
use openblade_protocol::{
    ReportPayload,
    cooling_pad::{
        self as codec, CUSTOM_EFFECT, Color, Command, DeviceMode, FanConfiguration, FanOwner,
        FanPreset, LED_COUNT, LightingConfiguration, LightingProfile,
    },
};
use std::cell::Cell;

type Admission<'a> = &'a dyn Fn() -> bool;

pub(crate) struct Device<S> {
    session: S,
    identity: String,
    /// A write may have reached the pad without being confirmed.
    uncertain: bool,
    mirror_active: bool,
    custom_buffer_owned: bool,
    restoration_baseline: Option<Box<DeviceSnapshot>>,
    brightness_region: Option<u8>,
    original_mirror_mode: Option<DeviceMode>,
    partial_mutation: bool,
    /// The firmware runs the preset set last by either owner and cannot
    /// report which one that was. Until this session confirms its own fan
    /// write, the firmware-owned selection is reported.
    running_owner: FanOwner,
    fan_write_confirmed: bool,
    /// The effect this session wrote last and confirmed. The strip shows the
    /// last effect written, so it identifies the showing record while that
    /// record still holds it.
    last_confirmed_effect: Option<LightingConfiguration>,
}

const UNAVAILABLE: &str = "Read and reconcile cooling-pad state before continuing.";

impl<S: Session> Device<S> {
    pub(crate) fn new(session: S, identity: String) -> Self {
        Self {
            session,
            identity,
            uncertain: false,
            mirror_active: false,
            custom_buffer_owned: false,
            restoration_baseline: None,
            brightness_region: None,
            original_mirror_mode: None,
            partial_mutation: false,
            running_owner: FanOwner::Firmware,
            fan_write_confirmed: false,
            last_confirmed_effect: None,
        }
    }

    pub(crate) fn identity(&self) -> &str {
        &self.identity
    }

    /// False once the session retired itself, for example after a timeout.
    pub(crate) fn usable(&self) -> bool {
        self.session.healthy()
    }

    /// `BindLightingBaseline`: the protected journal's own original lighting,
    /// which admits replacing the custom frame this service left showing.
    /// Pixels are never read or claimed.
    pub(crate) fn bind_lighting_baseline(
        &mut self,
        baseline: &DeviceSnapshot,
    ) -> Result<(), Fault> {
        self.require_writable()?;
        let original = |light: Option<LightingConfiguration>, profile| {
            light.is_some_and(|light| light.profile() == profile && light.effect() != CUSTOM_EFFECT)
        };
        if baseline.identity != self.identity
            || baseline.brightness_raw.is_none()
            || baseline.device_mode.is_none()
            || !original(baseline.lighting, LightingProfile::Stored)
            || !original(baseline.active_lighting, LightingProfile::Active)
        {
            return Err(Fault::refused(
                "The original lighting restoration state is incomplete.",
            ));
        }
        self.restoration_baseline = Some(Box::new(baseline.clone()));
        Ok(())
    }

    pub(crate) fn read_snapshot(&mut self, cancel: &Cancel) -> Result<DeviceSnapshot, Fault> {
        let fan = self.read_fan(self.running_owner, cancel)?;
        let target = self.query(&Command::target_query(), cancel)?;
        let mode = self.read_mode(cancel)?;
        let region = self.query(&Command::region_query(), cancel)?;
        let region = decoded(codec::decode_region(region.as_slice()))?;
        self.brightness_region = Some(region);
        let brightness = self
            .query(&Command::brightness_query(region), cancel)?
            .as_slice()[2];
        let stored = self.read_effect(LightingProfile::Stored, cancel)?;
        let active = self.read_effect(LightingProfile::Active, cancel)?;
        let fan_mode = if fan.preset == FanPreset::Off {
            Some(FanMode::Off)
        } else {
            (fan.owner == FanOwner::Synapse).then_some(FanMode::Fixed)
        };
        // Profile 1 is the stored effect and profile 0 the unsaved one; the
        // strip shows the last one written. Two different effects say which is
        // showing only when this session wrote the last one and its record
        // still holds it. A record with an effect that is not decoded (7 or 9)
        // is none, and the showing effect is then unknown.
        let lighting_mode = match (stored, active) {
            (Some(stored), Some(active)) if stored.effect() == active.effect() => {
                shown(stored.effect())
            }
            (Some(stored), Some(active)) => self
                .last_confirmed_effect
                .filter(|last| {
                    last.confirmed_by(match last.profile() {
                        LightingProfile::Stored => &stored,
                        LightingProfile::Active => &active,
                    })
                })
                .and_then(|last| shown(last.effect())),
            _ => None,
        };
        // Low, Medium and High report their configured speed; Smart presets
        // only the ramping speed from 0D/81.
        let target_rpm = if fan.preset.holds_speed() {
            Some(fan.configured_rpm)
        } else if fan.preset == FanPreset::Off {
            Some(0)
        } else {
            codec::decode_target(target.as_slice()[2])
        };
        Ok(DeviceSnapshot {
            identity: self.identity.clone(),
            fan_mode,
            target_rpm,
            brightness_percent: Some(codec::raw_to_percent(brightness)),
            lighting_mode,
            lighting_settings: None,
            fan: Some(fan),
            lighting: stored,
            active_lighting: active,
            brightness_raw: Some(brightness),
            device_mode: Some(mode),
        })
    }

    /// `SetFanAsync`: `rpm` for a mode with a speed, and the Smart preset for
    /// `Auto`.
    pub(crate) fn set_fan(
        &mut self,
        mode: FanMode,
        rpm: Option<i32>,
        smart: Option<FanPreset>,
        admission: Admission,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        let invalid = || Fault::Other("The cooling-pad fan request is invalid.".to_owned());
        let rpm = rpm.filter(|rpm| codec::is_target(*rpm));
        if !matches!(mode, FanMode::Off | FanMode::Keep) && rpm.is_none()
            || mode == FanMode::Auto && !smart.is_some_and(FanPreset::is_smart)
        {
            return Err(invalid());
        }
        self.require_writable()?;
        if mode == FanMode::Keep {
            return Ok(());
        }
        let written = self.write_fan_mode(mode, rpm, smart, admission, cancel);
        self.finish(written)
    }

    fn write_fan_mode(
        &mut self,
        mode: FanMode,
        rpm: Option<i32>,
        smart: Option<FanPreset>,
        admission: Admission,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        let firmware = |preset| FanConfiguration {
            owner: FanOwner::Firmware,
            preset,
            configured_rpm: 0,
        };
        let demand = |device: &mut Self| {
            // The verified echo confirms the demand; 0D/81 reports the ramping
            // speed, not this target.
            let command = decoded(rpm.and_then(Command::demand_set))?;
            device.write(&command, admission, cancel)
        };
        match mode {
            FanMode::Keep => Ok(()),
            FanMode::Auto => {
                // Synapse Smart selects the profile's preset in the
                // firmware-owned record, then 0D/01 carries each demand. Go
                // there directly. Skip the selection only when this session's
                // own confirmed write left exactly that preset running: the
                // firmware cannot report which owner wrote last.
                let preset = firmware(decoded(smart)?);
                let current = self.read_fan(self.running_owner, cancel)?;
                if !self.fan_write_confirmed
                    || self.running_owner != FanOwner::Firmware
                    || current != preset
                {
                    self.write_fan(preset, admission, cancel)?;
                }
                demand(self)
            }
            FanMode::HostCurve => {
                let current = self.read_fan(self.running_owner, cancel)?;
                // Preserve an already selected vendor Smart preset. Entry from
                // another mode goes directly to Quiet, the source-defined
                // Smart destination, with no Fixed or Medium reset.
                if current.owner != FanOwner::Firmware || !current.preset.is_smart() {
                    self.write_fan(firmware(FanPreset::Quiet), admission, cancel)?;
                }
                demand(self)
            }
            FanMode::Off => self.write_fan(firmware(FanPreset::Off), admission, cancel),
            FanMode::Fixed => {
                let fixed = FanConfiguration {
                    owner: FanOwner::Synapse,
                    preset: FanPreset::Medium,
                    configured_rpm: decoded(rpm)?,
                };
                self.write_fan(fixed, admission, cancel)
            }
        }
    }

    /// `SetLightingAsync` for settings that manage lighting.
    pub(crate) fn set_lighting(
        &mut self,
        settings: &Settings,
        admission: Admission,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        let Some(effect) = effect_for(settings) else {
            return Ok(());
        };
        self.require_writable()?;
        let written = self.write_lighting(settings, effect, admission, cancel);
        self.finish(written)
    }

    fn write_lighting(
        &mut self,
        settings: &Settings,
        effect: LightingConfiguration,
        admission: Admission,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        let mirror = settings.lighting_mode == LightingMode::KeyboardMirror;
        let baseline = self.read_snapshot(cancel)?;
        if mirror {
            // An effect read cannot recover another renderer's custom pixel
            // buffer, so replacing one is refused.
            let custom = [baseline.lighting, baseline.active_lighting]
                .into_iter()
                .flatten()
                .any(|light| light.effect() == CUSTOM_EFFECT);
            if custom && !self.custom_buffer_owned && self.restoration_baseline.is_none() {
                return Err(Fault::refused(
                    "Stop the existing custom lighting renderer before starting keyboard sync.",
                ));
            }
            let original = self
                .restoration_baseline
                .as_ref()
                .and_then(|saved| saved.device_mode)
                .or(baseline.device_mode);
            self.original_mirror_mode = self.original_mirror_mode.or(original);
            if baseline.device_mode != Some(DeviceMode::Driver) {
                self.write_mode(DeviceMode::Driver, admission, cancel)?;
            }
        }
        self.last_confirmed_effect = None;
        // Built-in effects persist in profile 1. Custom activation uses the
        // reviewed volatile profile 0.
        self.write(&Command::effect_set(&effect), admission, cancel)?;
        let raw = decoded(codec::percent_to_raw(settings.brightness_percent))?;
        self.write_brightness(raw, admission, cancel)?;
        self.mirror_active = mirror;
        let readback = self.read_effect(effect.profile(), cancel)?;
        if !readback.is_some_and(|readback| effect.confirmed_by(&readback)) {
            return Err(self.fail_readback(if mirror {
                "Cooling-pad custom activation was not confirmed."
            } else {
                "Cooling-pad effect readback differs from the request."
            }));
        }
        self.custom_buffer_owned |= mirror;
        self.last_confirmed_effect = Some(effect);
        if !mirror && let Some(saved) = self.original_mirror_mode {
            self.write_mode(saved, admission, cancel)?;
            self.original_mirror_mode = None;
        }
        Ok(())
    }

    /// `PushMirrorFrameAsync`. The reviewed source streams frames with the
    /// setter only: its completion confirms submission, not pixels, and no
    /// readback or retry is invented for it.
    pub(crate) fn push_mirror_frame(
        &mut self,
        colors: &[Color; LED_COUNT],
        admission: Admission,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        self.require_writable()?;
        if !self.mirror_active {
            return Err(Fault::refused("Keyboard lighting sync is inactive."));
        }
        let command = Command::frame_set(colors);
        let written = self
            .execute(&command, Some(admission), true, cancel)
            .map(drop);
        self.finish(written)
    }

    /// `RestoreAsync`: the parts of the saved baseline this service changed.
    pub(crate) fn restore(
        &mut self,
        baseline: &DeviceSnapshot,
        fan: bool,
        lighting: bool,
        admission: Admission,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        if baseline.identity != self.identity {
            return Err(Fault::refused(
                "Cooling-pad baseline belongs to another device.",
            ));
        }
        self.require_writable()?;
        let mut written = Ok(());
        if fan {
            written = self.restore_fan(baseline, admission, cancel);
        }
        if written.is_ok() && lighting {
            written = self.restore_lighting(baseline, admission, cancel);
        }
        self.finish(written)
    }

    fn restore_fan(
        &mut self,
        baseline: &DeviceSnapshot,
        admission: Admission,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        let fan = baseline
            .fan
            .ok_or_else(|| Fault::refused("The original fan configuration is unavailable."))?;
        self.write_fan(fan, admission, cancel)?;
        if fan.owner == FanOwner::Firmware
            && fan.preset.is_smart()
            && let Some(demand) = baseline.target_rpm.and_then(Command::demand_set)
        {
            // The verified echo confirms the demand, as in `write_fan_mode`.
            self.write(&demand, admission, cancel)?;
        }
        Ok(())
    }

    fn restore_lighting(
        &mut self,
        baseline: &DeviceSnapshot,
        admission: Admission,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        let stored = baseline
            .lighting
            .ok_or_else(|| Fault::refused("The original lighting effect is unavailable."))?;
        self.last_confirmed_effect = None;
        self.write(&Command::effect_set(&stored), admission, cancel)?;
        let raw = baseline
            .brightness_raw
            .ok_or_else(|| Fault::uncertain("The original brightness is unavailable."))?;
        self.write_brightness(raw, admission, cancel)?;
        if let Some(active) = baseline.active_lighting {
            self.write(&Command::effect_set(&active), admission, cancel)?;
            let readback = self.read_effect(LightingProfile::Active, cancel)?;
            if !readback.is_some_and(|readback| active.confirmed_by(&readback)) {
                return Err(
                    self.fail_readback("Cooling-pad active effect restoration was not confirmed.")
                );
            }
        }
        if let Some(mode) = baseline.device_mode
            && self.read_mode(cancel)? != mode
        {
            self.write_mode(mode, admission, cancel)?;
        }
        let readback = self.read_effect(LightingProfile::Stored, cancel)?;
        if !readback.is_some_and(|readback| stored.confirmed_by(&readback)) {
            return Err(self.fail_readback("Cooling-pad lighting restoration was not confirmed."));
        }
        // The active record is written after the stored one when the baseline
        // has it.
        self.last_confirmed_effect = Some(baseline.active_lighting.unwrap_or(stored));
        self.mirror_active = false;
        self.custom_buffer_owned = false;
        self.original_mirror_mode = None;
        Ok(())
    }

    fn write_fan(
        &mut self,
        state: FanConfiguration,
        admission: Admission,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        // A retained record managed's `FanSet` throws for reaches the pad no
        // more than it does there.
        let command = Command::fan_set(state)
            .ok_or_else(|| Fault::Other("Invalid cooling-pad fan configuration.".to_owned()))?;
        self.write(&command, admission, cancel)?;
        // The firmware records the selection under the writing owner; confirm
        // that owner's record.
        if self.read_fan(state.owner, cancel)? != state {
            return Err(
                self.fail_readback("Cooling-pad fan-mode readback differs from the request.")
            );
        }
        self.running_owner = state.owner;
        self.fan_write_confirmed = true;
        Ok(())
    }

    fn write_mode(
        &mut self,
        mode: DeviceMode,
        admission: Admission,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        self.write(&Command::device_mode_set(mode), admission, cancel)?;
        if self.read_mode(cancel)? != mode {
            return Err(
                self.fail_readback("Cooling-pad device-mode readback differs from the request.")
            );
        }
        Ok(())
    }

    fn write_brightness(
        &mut self,
        raw: u8,
        admission: Admission,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        let region = self
            .brightness_region
            .ok_or_else(|| Fault::refused("Cooling-pad lighting geometry has not been read."))?;
        self.write(&Command::brightness_set(raw), admission, cancel)?;
        let stored = self.query(&Command::brightness_query(region), cancel)?;
        if stored.as_slice()[2] != raw {
            return Err(
                self.fail_readback("Cooling-pad brightness readback differs from the request.")
            );
        }
        Ok(())
    }

    fn read_fan(&mut self, owner: FanOwner, cancel: &Cancel) -> Result<FanConfiguration, Fault> {
        let reply = self.query(&Command::fan_query(owner), cancel)?;
        decoded(codec::decode_fan(reply.as_slice(), owner))
    }

    fn read_mode(&mut self, cancel: &Cancel) -> Result<DeviceMode, Fault> {
        let reply = self.query(&Command::device_mode_query(), cancel)?;
        decoded(codec::decode_device_mode(reply.as_slice()))
    }

    /// None for a record with an effect that is not decoded.
    fn read_effect(
        &mut self,
        profile: LightingProfile,
        cancel: &Cancel,
    ) -> Result<Option<LightingConfiguration>, Fault> {
        let reply = self.query(&Command::effect_query(profile), cancel)?;
        Ok(codec::decode_effect(reply.as_slice(), profile))
    }

    fn query(&mut self, command: &Command, cancel: &Cancel) -> Result<ReportPayload, Fault> {
        self.execute(command, None, false, cancel).and_then(decoded)
    }

    fn write(
        &mut self,
        command: &Command,
        admission: Admission,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        self.execute(command, Some(admission), false, cancel)
            .map(drop)
    }

    /// `Execute`: one exchange and what its failure leaves known.
    fn execute(
        &mut self,
        command: &Command,
        admission: Option<Admission>,
        set_only: bool,
        cancel: &Cancel,
    ) -> Result<Option<ReportPayload>, Fault> {
        if self.uncertain {
            return Err(Fault::uncertain(
                "Cooling-pad writes require explicit recovery after an uncertain operation.",
            ));
        }
        let write = admission.is_some();
        let revoked = Cell::new(false);
        let submission = admission.map(|allowed| {
            || {
                let admitted = !cancel.requested() && allowed() && !cancel.requested();
                revoked.set(!admitted);
                admitted
            }
        });
        let submission = submission.as_ref().map(|allowed| allowed as Admission);
        let refusal = match self.session.execute(command, submission, set_only, cancel) {
            Ok(reply) => {
                self.partial_mutation |= write;
                return Ok(reply);
            }
            Err(refusal) => refusal,
        };
        let revoked = revoked.get();
        if matches!(refusal.kind, Kind::Canceled | Kind::Timeout) {
            // A caller that stopped waiting learns nothing of a setter that
            // reached the pad. A setter the session never submitted, because it
            // was canceled first, changed nothing.
            let unsent = refusal.kind == Kind::Canceled && self.session.healthy();
            self.uncertain |= self.partial_mutation || write && !unsent;
            return Err(if self.uncertain {
                Fault::uncertain("Cooling-pad completion is uncertain; further writes are paused.")
            } else if refusal.kind == Kind::Canceled {
                Fault::Canceled
            } else {
                Fault::Timeout
            });
        }
        let blocked = matches!(
            refusal.kind,
            Kind::IdentityBlocked | Kind::ConflictBlocked | Kind::ConflictDetectionFailed
        );
        let unsent = blocked || matches!(refusal.kind, Kind::Disposed | Kind::Poisoned);
        if blocked && !revoked {
            // A real controller or identity boundary ends pixel ownership, and
            // another controller may have written since. A closed local
            // admission keeps the healthy renderer.
            self.custom_buffer_owned = false;
            self.restoration_baseline = None;
            self.mirror_active = false;
            self.last_confirmed_effect = None;
        }
        if unsent && !self.partial_mutation {
            cancel.check()?;
        }
        self.uncertain |= self.partial_mutation || write && !unsent;
        Err(Fault::Operation {
            message: refusal.describe(command),
            unknown: self.uncertain,
            deferred: write && revoked && unsent && !self.uncertain,
        })
    }

    fn require_writable(&mut self) -> Result<(), Fault> {
        if self.uncertain {
            return Err(Fault::uncertain(UNAVAILABLE));
        }
        self.partial_mutation = false;
        Ok(())
    }

    fn fail_readback(&mut self, message: &str) -> Fault {
        self.uncertain = true;
        Fault::uncertain(message)
    }

    /// The end of one write: `MapFailure`. A failure after a completed setter
    /// leaves the pad partly written, so it is uncertain whatever it was.
    fn finish(&mut self, written: Result<(), Fault>) -> Result<(), Fault> {
        let partial = std::mem::take(&mut self.partial_mutation);
        let fault = match written {
            Ok(()) => return Ok(()),
            Err(Fault::Canceled) if !partial => return Err(Fault::Canceled),
            Err(fault) => fault,
        };
        self.uncertain |= partial;
        Err(match fault {
            Fault::Operation {
                message,
                unknown,
                deferred,
            } => Fault::Operation {
                unknown: unknown || self.uncertain,
                deferred: deferred && !self.uncertain,
                message,
            },
            other => Fault::Operation {
                message: other.message().to_owned(),
                unknown: self.uncertain,
                deferred: false,
            },
        })
    }
}

/// A reply its command already validated, or a request already checked. None
/// is a defect here, never pad state.
fn decoded<T>(value: Option<T>) -> Result<T, Fault> {
    value.ok_or_else(|| Fault::Other("The cooling-pad reply is invalid.".to_owned()))
}

/// `EffectFor`; none for `Keep`.
pub(crate) fn effect_for(settings: &Settings) -> Option<LightingConfiguration> {
    let stored = |effect, flags, rate, colors: &[Color]| {
        LightingConfiguration::new(LightingProfile::Stored, effect, flags, rate, colors)
    };
    match settings.lighting_mode {
        LightingMode::Keep => None,
        LightingMode::Off => stored(0, 0, 0, &[]),
        LightingMode::Static => stored(1, 0, 0, &[settings.color]),
        LightingMode::Breathing => match settings.secondary_color {
            Some(second) => stored(2, 0, 0, &[settings.color, second]),
            None => stored(2, 0, 0, &[settings.color]),
        },
        LightingMode::Spectrum => stored(3, 0, 0, &[]),
        LightingMode::Wave => stored(4, settings.wave_direction.wire() as u8, 40, &[]),
        LightingMode::KeyboardMirror => {
            LightingConfiguration::new(LightingProfile::Active, CUSTOM_EFFECT, 0, 0, &[])
        }
    }
}

/// `DecodeLight`.
fn shown(effect: u8) -> Option<LightingMode> {
    Some(match effect {
        0 => LightingMode::Off,
        1 => LightingMode::Static,
        2 => LightingMode::Breathing,
        3 => LightingMode::Spectrum,
        4 => LightingMode::Wave,
        CUSTOM_EFFECT => LightingMode::KeyboardMirror,
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
