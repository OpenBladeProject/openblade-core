//! The RC21-0230 laptop cooling pad's reports, C# `CoolingPadProtocol`: the
//! 0D fan, 00 device-mode and 0F lighting commands of USB product `0F43`,
//! firmware 1.10.00. They describe configured state, never a measured speed.
//! See docs/cooling-pad.md for the reviewed Synapse modules and firmware
//! offsets behind each layout. This codec grants no I/O authority.
//!
//! The pad is a separate USB device. Its 0D and 0F payloads differ from the
//! laptop's own, so nothing here is a laptop command and no laptop codec
//! borrows from it. The whole module exists only with the `cooling-pad`
//! feature, which only the host's `service-cooling-pad-v1` composition
//! enables, and in this module's tests.
use crate::{MAXIMUM_PAYLOAD_LENGTH, RazerReport, ReportPayload};
pub use openblade_types::ProtocolValidationFailure;

/// `CoolingPadProtocol.LedCount`.
pub const LED_COUNT: usize = 18;
/// `CoolingPadProtocol.MaximumConfiguredRpm`.
pub const MAXIMUM_CONFIGURED_RPM: i32 = 3200;
const MINIMUM_CONFIGURED_RPM: i32 = 500;
const RPM_STEP: i32 = 50;
/// The firmware's one effect record (image 0x65BA).
const EFFECT_RESPONSE_LENGTH: usize = 12;

/// One color, red, green and blue.
pub type Color = [u8; 3];

/// Managed `CoolingPadFanOwnership`: whose selection a fan record holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum FanOwner {
    Firmware = 0,
    Synapse = 1,
}

impl FanOwner {
    pub const fn from_wire(value: i32) -> Option<Self> {
        Some(match value {
            0 => Self::Firmware,
            1 => Self::Synapse,
            _ => return None,
        })
    }
}

/// Managed `CoolingPadFanPreset`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum FanPreset {
    Low = 0,
    Medium = 1,
    High = 2,
    Quiet = 3,
    Balanced = 4,
    Performance = 5,
    Off = 6,
}

impl FanPreset {
    pub const fn from_wire(value: i32) -> Option<Self> {
        Some(match value {
            0 => Self::Low,
            1 => Self::Medium,
            2 => Self::High,
            3 => Self::Quiet,
            4 => Self::Balanced,
            5 => Self::Performance,
            6 => Self::Off,
            _ => return None,
        })
    }

    /// Low, Medium and High hold a configured speed.
    pub const fn holds_speed(self) -> bool {
        matches!(self, Self::Low | Self::Medium | Self::High)
    }

    /// Quiet, Balanced and Performance follow 0D/01 demands.
    pub const fn is_smart(self) -> bool {
        matches!(self, Self::Quiet | Self::Balanced | Self::Performance)
    }
}

/// Managed `CoolingPadFanConfiguration`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FanConfiguration {
    pub owner: FanOwner,
    pub preset: FanPreset,
    pub configured_rpm: i32,
}

/// Managed `CoolingPadDeviceMode`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum DeviceMode {
    Normal = 0,
    Driver = 3,
}

impl DeviceMode {
    pub const fn from_wire(value: i32) -> Option<Self> {
        Some(match value {
            0 => Self::Normal,
            3 => Self::Driver,
            _ => return None,
        })
    }
}

/// The two effect records: the volatile profile 0 and the stored profile 1.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum LightingProfile {
    Active = 0,
    Stored = 1,
}

/// Managed `CoolingPadLightingConfiguration`. Its region is always 0, the
/// only region a setter admits, and its effect always one the firmware is
/// reviewed to store (0 to 4 and 8), which `new` enforces.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LightingConfiguration {
    profile: LightingProfile,
    effect: u8,
    flags: u8,
    rate: u8,
    count: u8,
    colors: [Color; 2],
}

/// The custom effect, which shows host frames.
pub const CUSTOM_EFFECT: u8 = 8;

impl LightingConfiguration {
    /// None for an effect that is not reviewed or more than two colors.
    pub fn new(
        profile: LightingProfile,
        effect: u8,
        flags: u8,
        rate: u8,
        colors: &[Color],
    ) -> Option<Self> {
        if !matches!(effect, 0..=4 | CUSTOM_EFFECT) || colors.len() > 2 {
            return None;
        }
        let mut stored = [[0; 3]; 2];
        stored[..colors.len()].copy_from_slice(colors);
        Some(Self {
            profile,
            effect,
            flags,
            rate,
            count: colors.len() as u8,
            colors: stored,
        })
    }

    pub const fn profile(&self) -> LightingProfile {
        self.profile
    }
    pub const fn effect(&self) -> u8 {
        self.effect
    }
    pub const fn flags(&self) -> u8 {
        self.flags
    }
    pub const fn rate(&self) -> u8 {
        self.rate
    }
    pub fn colors(&self) -> &[Color] {
        &self.colors[..usize::from(self.count)]
    }

    /// `ConfirmsEffect`: whether `readback` confirms this request, over only
    /// the fields the firmware stores (image 0x6E40). Effect 8 stores only
    /// its effect ID. Other effects store flags, rate and count; color slot 1
    /// only for Static (1); color slot 2 from every request.
    pub fn confirmed_by(&self, readback: &Self) -> bool {
        if self.profile != readback.profile || self.effect != readback.effect {
            return false;
        }
        if self.effect == CUSTOM_EFFECT {
            return true;
        }
        self.flags == readback.flags
            && self.rate == readback.rate
            && self.count == readback.count
            && (self.effect != 1 || self.count == 0 || self.colors[0] == readback.colors[0])
            && (self.count < 2 || self.colors[1] == readback.colors[1])
    }
}

/// How a correlated successful reply is judged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Reply {
    Fan(FanOwner),
    Target,
    DeviceMode,
    Region,
    Brightness(u8),
    Effect(LightingProfile),
    /// Empty, or the request's own payload.
    Echo,
}

/// One typed command with its reply rule.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Command {
    request: RazerReport,
    reply: Reply,
}

/// Why a reply was refused, with the payload of a correlated reply whose
/// content the command does not cover.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplyFault {
    pub failure: ProtocolValidationFailure,
    pub rejected: Option<ReportPayload>,
}

impl Command {
    /// `Execute`'s fixed transaction IDs: 0x1F for lighting, else 0x02.
    fn new(class: u8, id: u8, payload: &[u8], reply: Reply) -> Self {
        let transaction = if class == 0x0F { 0x1F } else { 0x02 };
        Self {
            request: RazerReport::create(transaction, class, id, payload)
                .expect("a bounded cooling-pad payload"),
            reply,
        }
    }

    fn echo(class: u8, id: u8, payload: &[u8]) -> Self {
        Self::new(class, id, payload, Reply::Echo)
    }

    /// `FanQuery`: 0D/90 for one owner's selection.
    pub fn fan_query(owner: FanOwner) -> Self {
        Self::new(0x0D, 0x90, &[owner as u8, 0, 0], Reply::Fan(owner))
    }

    /// `TargetQuery`: 0D/81, the ramping speed. It cannot confirm a target.
    pub fn target_query() -> Self {
        Self::new(0x0D, 0x81, &[1, 5, 0], Reply::Target)
    }

    pub fn device_mode_query() -> Self {
        Self::new(0x00, 0x84, &[0, 0], Reply::DeviceMode)
    }

    pub fn region_query() -> Self {
        Self::new(0x0F, 0x80, &[0; MAXIMUM_PAYLOAD_LENGTH], Reply::Region)
    }

    pub fn brightness_query(region: u8) -> Self {
        Self::new(0x0F, 0x84, &[1, region, 0], Reply::Brightness(region))
    }

    pub fn effect_query(profile: LightingProfile) -> Self {
        let mut payload = [0; MAXIMUM_PAYLOAD_LENGTH];
        payload[0] = profile as u8;
        Self::new(0x0F, 0x82, &payload, Reply::Effect(profile))
    }

    /// `FanSet`: none where managed throws. Image 0x3290: the Synapse owner
    /// accepts only Low, Medium and High; those need a 500 to 3200 RPM speed
    /// in 50 RPM steps, and every other preset none.
    pub fn fan_set(state: FanConfiguration) -> Option<Self> {
        let speed = state.preset.holds_speed();
        if state.owner == FanOwner::Synapse && !speed
            || if speed {
                !is_target(state.configured_rpm)
            } else {
                state.configured_rpm != 0
            }
        {
            return None;
        }
        Some(Self::echo(
            0x0D,
            0x10,
            &[
                state.owner as u8,
                state.preset as u8,
                (state.configured_rpm / RPM_STEP) as u8,
            ],
        ))
    }

    /// `DemandSet`: 0D/01, the target a Smart preset follows.
    pub fn demand_set(rpm: i32) -> Option<Self> {
        is_target(rpm).then(|| Self::echo(0x0D, 0x01, &[1, 5, (rpm / RPM_STEP) as u8]))
    }

    pub fn device_mode_set(mode: DeviceMode) -> Self {
        Self::echo(0x00, 0x04, &[mode as u8, 0])
    }

    pub fn brightness_set(raw: u8) -> Self {
        Self::echo(0x0F, 0x04, &[1, 0, raw])
    }

    pub fn effect_set(effect: &LightingConfiguration) -> Self {
        let mut payload = [0; 12];
        payload[..6].copy_from_slice(&[
            effect.profile as u8,
            0,
            effect.effect,
            effect.flags,
            effect.rate,
            effect.count,
        ]);
        let mut length = 6;
        for color in effect.colors() {
            payload[length..length + 3].copy_from_slice(color);
            length += 3;
        }
        Self::echo(0x0F, 0x02, &payload[..length])
    }

    /// `FrameSet`: one host frame for the custom effect. The reviewed source
    /// submits it without a reply.
    pub fn frame_set(colors: &[Color; LED_COUNT]) -> Self {
        let mut payload = [0; 5 + LED_COUNT * 3];
        payload[4] = LED_COUNT as u8 - 1;
        for (cell, color) in payload[5..].chunks_exact_mut(3).zip(colors) {
            cell.copy_from_slice(color);
        }
        Self::echo(0x0F, 0x03, &payload)
    }

    pub fn request(&self) -> &RazerReport {
        &self.request
    }

    /// The class and command ID a failure names.
    pub fn code(&self) -> (u8, u8) {
        (self.request.command_class, self.request.command_id)
    }

    /// The shared envelope precedence, then this command's length and
    /// content rule.
    pub fn validate(&self, response: &[u8]) -> Result<ReportPayload, ReplyFault> {
        // Target, device mode and nothing else have a fixed reply length;
        // the others bound a variable one by content.
        let length = match self.reply {
            Reply::Target | Reply::Brightness(_) => Some(3),
            Reply::DeviceMode => Some(2),
            _ => None,
        };
        let payload = self
            .request
            .validate_response(response, length)
            .map_err(|failure| ReplyFault {
                failure,
                rejected: None,
            })?;
        let bytes = payload.as_slice();
        let accepted = match self.reply {
            Reply::Fan(owner) => decode_fan(bytes, owner).is_some(),
            Reply::Target => matches!(bytes, [1, 5, _]),
            Reply::DeviceMode => decode_device_mode(bytes).is_some(),
            Reply::Region => decode_region(bytes).is_some(),
            Reply::Brightness(region) => matches!(bytes, [1, stored, _] if *stored == region),
            Reply::Effect(profile) => is_effect_reply(bytes, profile),
            Reply::Echo => bytes.is_empty() || bytes == self.request.payload.as_slice(),
        };
        if accepted {
            Ok(payload)
        } else {
            Err(ReplyFault {
                failure: ProtocolValidationFailure::PayloadValidator,
                rejected: Some(payload),
            })
        }
    }
}

/// `ValidateTarget`: 500 to 3200 RPM in 50 RPM steps.
pub fn is_target(rpm: i32) -> bool {
    (MINIMUM_CONFIGURED_RPM..=MAXIMUM_CONFIGURED_RPM).contains(&rpm) && rpm % RPM_STEP == 0
}

/// `TryDecodeFan`: Low, Medium and High reply with three bytes including
/// their speed, other presets with two.
pub fn decode_fan(payload: &[u8], owner: FanOwner) -> Option<FanConfiguration> {
    let (stored, preset, speed) = match *payload {
        [stored, preset] => (stored, preset, None),
        [stored, preset, speed] => (stored, preset, Some(speed)),
        _ => return None,
    };
    let preset = FanPreset::from_wire(i32::from(preset))?;
    if stored != owner as u8
        || preset.holds_speed() != speed.is_some()
        || speed.is_some_and(|speed| speed > 64)
    {
        return None;
    }
    Some(FanConfiguration {
        owner,
        preset,
        configured_rpm: i32::from(speed.unwrap_or(0)) * RPM_STEP,
    })
}

/// `DecodeTarget`: the target a 0D/81 speed reports, or none while the ramp
/// is above any target.
pub fn decode_target(speed: u8) -> Option<i32> {
    (speed <= 64).then_some(i32::from(speed) * RPM_STEP)
}

pub fn decode_device_mode(payload: &[u8]) -> Option<DeviceMode> {
    match *payload {
        [mode, 0] => DeviceMode::from_wire(i32::from(mode)),
        _ => None,
    }
}

/// `TryDecodeRegion`: the region ID of the single 18-LED strip (image
/// 0x657C). No other geometry is admitted.
pub fn decode_region(payload: &[u8]) -> Option<u8> {
    ((5..=80).contains(&payload.len())
        && payload.len().is_multiple_of(5)
        && payload[3] == 1
        && usize::from(payload[4]) == LED_COUNT)
        .then(|| payload[0])
}

/// `TryDecodeEffect`: the twelve-byte effect record (image 0x65BA). Byte 0
/// is a constant zero, not the profile, so the queried profile is supplied.
/// The stored region ID is not interpreted, and slots beyond the count keep
/// earlier bytes that are not part of the effect.
pub fn decode_effect(payload: &[u8], profile: LightingProfile) -> Option<LightingConfiguration> {
    if payload.len() != EFFECT_RESPONSE_LENGTH || payload[0] != 0 || payload[5] > 2 {
        return None;
    }
    let slots = [
        [payload[6], payload[7], payload[8]],
        [payload[9], payload[10], payload[11]],
    ];
    LightingConfiguration::new(
        profile,
        payload[2],
        payload[3],
        payload[4],
        &slots[..usize::from(payload[5])],
    )
}

/// `IsEffectReply`: firmware 1.10.00 also has effects 7 and 9, which the
/// pad's own lighting button selects. They are not decoded, so their record
/// is accepted as unknown lighting instead of failing the whole read.
fn is_effect_reply(payload: &[u8], profile: LightingProfile) -> bool {
    decode_effect(payload, profile).is_some()
        || payload.len() == EFFECT_RESPONSE_LENGTH && payload[0] == 0 && matches!(payload[2], 7 | 9)
}

/// `PercentToRaw`: none outside 0 to 100.
pub fn percent_to_raw(percent: i32) -> Option<u8> {
    (0..=100)
        .contains(&percent)
        .then(|| (percent * 255 / 100) as u8)
}

/// `RawToPercent`.
pub fn raw_to_percent(raw: u8) -> i32 {
    (i32::from(raw) * 100 + 254) / 255
}

/// `KeyboardLightingFrameStream.Publish`: the pad's strip for one keyboard
/// frame, each LED the truncated mean of its share of the columns. None for
/// a frame whose color count is not `columns * rows`.
pub fn mirror_strip(colors: &[Color], columns: usize, rows: usize) -> Option<[Color; LED_COUNT]> {
    if columns < 1 || rows < 1 || columns.checked_mul(rows) != Some(colors.len()) {
        return None;
    }
    let mut strip = [[0; 3]; LED_COUNT];
    for (led, cell) in strip.iter_mut().enumerate() {
        let start = led * columns / LED_COUNT;
        let end = ((led + 1) * columns / LED_COUNT)
            .max(start + 1)
            .min(columns);
        let mut sums = [0u32; 3];
        for row in colors.chunks_exact(columns) {
            for color in &row[start..end] {
                for (sum, channel) in sums.iter_mut().zip(color) {
                    *sum += u32::from(*channel);
                }
            }
        }
        let count = ((end - start) * rows) as u32;
        *cell = sums.map(|sum| (sum / count) as u8);
    }
    Some(strip)
}

#[cfg(test)]
mod tests;
