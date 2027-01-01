//! Keyboard lighting transports, host frame geometry, logo storage and extra
//! zones.

/// Managed `LightingEffect`, with its wire values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Effect {
    Off = 0,
    Static = 1,
    Spectrum = 2,
    Breathing = 3,
    Reactive = 4,
    Tidal = 5,
    Starlight = 6,
    Wave = 7,
    Wheel = 8,
    Ripple = 9,
    AmbientAwareness = 10,
    AudioMeter = 11,
    Fire = 12,
    Sequence = 13,
}
use Effect::{
    AmbientAwareness, AudioMeter, Breathing, Fire, Off, Reactive, Ripple, Sequence, Spectrum,
    Starlight, Static, Tidal, Wave, Wheel,
};

/// Managed `BreathingColorMode`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BreathingMode {
    Random,
    Single,
    Dual,
}

/// Managed `LightingDirection`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WaveDirection {
    Leftward,
    Rightward,
}

/// One effect with every setting that chooses its command. The settings left
/// out, such as colors, brightness and duration, change only the bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectRequest {
    Off,
    Static,
    Spectrum,
    Breathing(BreathingMode),
    Reactive,
    Tidal,
    Starlight,
    Wave(WaveDirection),
    Wheel,
    Ripple,
    AmbientAwareness,
    AudioMeter,
    Fire,
    Sequence,
}

impl EffectRequest {
    #[must_use]
    pub const fn effect(self) -> Effect {
        match self {
            Self::Off => Off,
            Self::Static => Static,
            Self::Spectrum => Spectrum,
            Self::Breathing(_) => Breathing,
            Self::Reactive => Reactive,
            Self::Tidal => Tidal,
            Self::Starlight => Starlight,
            Self::Wave(_) => Wave,
            Self::Wheel => Wheel,
            Self::Ripple => Ripple,
            Self::AmbientAwareness => AmbientAwareness,
            Self::AudioMeter => AudioMeter,
            Self::Fire => Fire,
            Self::Sequence => Sequence,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BreathingColors {
    Random,
    RandomOrSingle,
    /// Random, one color or two colors.
    All,
}

impl BreathingColors {
    const fn offers(self, mode: BreathingMode) -> bool {
        match mode {
            BreathingMode::Random => true,
            BreathingMode::Single => !matches!(self, Self::Random),
            BreathingMode::Dual => matches!(self, Self::All),
        }
    }
}

/// The reviewed keyboard backend. Its commands are the model's own; no variant
/// is a fallback for another.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Keyboard {
    /// The physically validated backends, whose frames and effects belong to
    /// their own lighting oracle.
    Validated,
    /// Brightness only. Effects are observed in the sources and not written.
    BrightnessOnly,
    /// 0F/02 effects with 0F/82 readback of the saved bank. Managed uses it for
    /// random breathing and the rightward wave only: the host renders breathing
    /// in chosen colors and the leftward wave. Static is a frame.
    SavedBank {
        /// Argument bytes of the 0F/82 query, all zero after the first two.
        effect_query_length: u8,
    },
    /// 0F/02 effects, 03/0A Static and breathing in one color, and 03/8A color
    /// readback.
    SingleZone,
    /// 03/0A effects. The keyboard has no effect readback.
    WithoutEffectReadback,
    /// 03/0A effects with the 12-byte 0F/82 readback of the keyboard MCU.
    McuStandardSetter,
    /// 0F/02 effects with the 12-byte 0F/82 readback of the keyboard MCU.
    McuExtendedSetter,
}

/// The command that starts one effect.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Setter {
    /// 0F/02.
    Extended,
    /// 03/0A.
    Standard,
    /// One full frame: every 03/0B row, then the 03/0A selection.
    Frame,
    /// Frames the host renders for as long as the effect runs.
    HostFrames,
}

/// How a complete frame is selected after its 03/0B rows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameSelection {
    /// 03/0A `05 00`.
    Standard,
    /// 0F/02 `00 05 08`, once per region.
    Extended,
}

/// The volatile 03/0B frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Frame {
    /// Rows per frame, the vapor chamber row included.
    pub rows: u8,
    pub columns: u8,
    /// Argument bytes per row.
    pub row_length: u8,
    /// Rows carry transaction 0xFF instead of the session's own.
    pub fixed_transaction: bool,
    pub selection: FrameSelection,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lighting {
    pub keyboard: Keyboard,
    /// Effects managed offers and writes.
    pub effects: &'static [Effect],
    /// Effects the vendor sources show, writable or not.
    pub observed_effects: &'static [Effect],
    pub breathing: BreathingColors,
    /// Managed offers both wave directions. Every model with Wave does.
    pub wave_direction: bool,
    pub frame: Option<Frame>,
    /// Byte 0 of every 03/80, 03/82, 03/00 and 03/02 logo command. `None` means
    /// the model has no logo control.
    pub logo_storage: Option<u8>,
    /// The vapor chamber (region 38) and the touchpad status indicator.
    pub vapor_chamber_and_touchpad: bool,
    /// Managed's reviewed key layout for host-rendered frames.
    pub layout: Option<&'static str>,
}

impl Keyboard {
    /// Byte 0 of the 03/83 and 03/03 brightness commands: 0 on the keyboard MCU
    /// backends and 1 on the others.
    #[must_use]
    pub const fn brightness_storage(self) -> u8 {
        match self {
            Self::McuStandardSetter | Self::McuExtendedSetter => 0,
            Self::Validated
            | Self::BrightnessOnly
            | Self::SavedBank { .. }
            | Self::SingleZone
            | Self::WithoutEffectReadback => 1,
        }
    }
}

impl Lighting {
    /// The command that starts an effect, or none when managed does not write
    /// this request or the validated backend owns it.
    #[must_use]
    pub fn setter(&self, request: EffectRequest) -> Option<Setter> {
        use EffectRequest as Request;
        if !self.effects.contains(&request.effect())
            || matches!(request, Request::Breathing(mode) if !self.breathing.offers(mode))
        {
            return None;
        }
        let built_in = match self.keyboard {
            Keyboard::Validated | Keyboard::BrightnessOnly => return None,
            Keyboard::SavedBank { .. } | Keyboard::SingleZone | Keyboard::McuExtendedSetter => {
                Setter::Extended
            }
            Keyboard::WithoutEffectReadback | Keyboard::McuStandardSetter => Setter::Standard,
        };
        Some(match (self.keyboard, request) {
            (Keyboard::SavedBank { .. }, Request::Static) => Setter::Frame,
            (
                Keyboard::SavedBank { .. },
                Request::Breathing(BreathingMode::Single | BreathingMode::Dual)
                | Request::Wave(WaveDirection::Leftward),
            ) => Setter::HostFrames,
            (Keyboard::SingleZone, Request::Static | Request::Breathing(BreathingMode::Single)) => {
                Setter::Standard
            }
            // This firmware has no built-in Spectrum.
            (Keyboard::McuExtendedSetter, Request::Spectrum) => Setter::HostFrames,
            (
                _,
                Request::Off
                | Request::Static
                | Request::Spectrum
                | Request::Breathing(_)
                | Request::Wave(_),
            ) => built_in,
            _ => Setter::HostFrames,
        })
    }
}

const ALL_EFFECTS: &[Effect] = &[
    Off,
    Static,
    Spectrum,
    Breathing,
    Reactive,
    Tidal,
    Starlight,
    Wave,
    Wheel,
    Ripple,
    AmbientAwareness,
    AudioMeter,
    Fire,
    Sequence,
];
/// Every frame effect that needs no key map.
const WITHOUT_KEY_EFFECTS: &[Effect] = &[
    Off,
    Static,
    Spectrum,
    Breathing,
    Tidal,
    Starlight,
    Wave,
    Wheel,
    AmbientAwareness,
    AudioMeter,
    Fire,
];
const BUILT_IN: &[Effect] = &[Off, Static, Spectrum, Breathing, Wave];
const OBSERVED: &[Effect] = &[
    Static,
    Spectrum,
    Breathing,
    Reactive,
    Tidal,
    Starlight,
    Wave,
    Wheel,
    Ripple,
    AmbientAwareness,
    AudioMeter,
    Fire,
];
const OBSERVED_FIRST_REVIEW: &[Effect] = &[
    Off, Static, Spectrum, Breathing, Reactive, Starlight, Wave, Ripple,
];

const fn validated(logo_storage: u8, layout: &'static str) -> Lighting {
    Lighting {
        keyboard: Keyboard::Validated,
        effects: ALL_EFFECTS,
        observed_effects: &[],
        breathing: BreathingColors::All,
        wave_direction: true,
        frame: None,
        logo_storage: Some(logo_storage),
        vapor_chamber_and_touchpad: false,
        layout: Some(layout),
    }
}

const BRIGHTNESS: Lighting = Lighting {
    keyboard: Keyboard::BrightnessOnly,
    effects: &[],
    observed_effects: OBSERVED,
    breathing: BreathingColors::Random,
    wave_direction: false,
    frame: None,
    logo_storage: None,
    vapor_chamber_and_touchpad: false,
    layout: None,
};
const BRIGHTNESS_AND_LOGO: Lighting = Lighting {
    logo_storage: Some(0),
    ..BRIGHTNESS
};
const WITHOUT_READBACK: Lighting = Lighting {
    keyboard: Keyboard::WithoutEffectReadback,
    effects: BUILT_IN,
    breathing: BreathingColors::All,
    wave_direction: true,
    ..BRIGHTNESS_AND_LOGO
};
const WITHOUT_READBACK_OR_LOGO: Lighting = Lighting {
    logo_storage: None,
    ..WITHOUT_READBACK
};
/// Base models. Their sources show no Wave.
const WITHOUT_WAVE: Lighting = Lighting {
    effects: &[Off, Static, Spectrum, Breathing],
    observed_effects: &[Static, Spectrum, Breathing, Tidal, AudioMeter],
    wave_direction: false,
    ..WITHOUT_READBACK_OR_LOGO
};
const STEALTH: Lighting = Lighting {
    observed_effects: &[Static, Spectrum, Breathing, AudioMeter],
    ..WITHOUT_WAVE
};
const MCU_STANDARD: Lighting = Lighting {
    keyboard: Keyboard::McuStandardSetter,
    effects: WITHOUT_KEY_EFFECTS,
    frame: Some(Frame {
        rows: 6,
        columns: 16,
        row_length: 52,
        fixed_transaction: false,
        selection: FrameSelection::Extended,
    }),
    ..WITHOUT_READBACK
};
const MCU_EXTENDED: Lighting = Lighting {
    keyboard: Keyboard::McuExtendedSetter,
    ..WITHOUT_READBACK
};
const SAVED_BANK_FRAME: Frame = Frame {
    rows: 6,
    columns: 16,
    row_length: 52,
    fixed_transaction: false,
    selection: FrameSelection::Standard,
};
/// 70-byte rows under the fixed transaction.
const PADDED_FRAME: Frame = Frame {
    row_length: 70,
    fixed_transaction: true,
    ..SAVED_BANK_FRAME
};
const SAVED_BANK: Lighting = Lighting {
    keyboard: Keyboard::SavedBank {
        effect_query_length: 3,
    },
    effects: WITHOUT_KEY_EFFECTS,
    observed_effects: OBSERVED_FIRST_REVIEW,
    breathing: BreathingColors::All,
    wave_direction: true,
    frame: Some(SAVED_BANK_FRAME),
    logo_storage: Some(1),
    vapor_chamber_and_touchpad: false,
    layout: None,
};

pub(super) const RZ09_0581: Lighting = validated(1, "openblade.razer.rz09-0581.keyboard.6x17.v1");
pub(super) const RZ09_0528: Lighting = validated(0, "openblade.razer.rz09-0528.keyboard.6x17.v1");
pub(super) const RZ09_0483: Lighting = SAVED_BANK;
pub(super) const RZ09_0482: Lighting = Lighting {
    keyboard: Keyboard::SavedBank {
        effect_query_length: 4,
    },
    frame: Some(PADDED_FRAME),
    ..SAVED_BANK
};
pub(super) const RZ09_0530: Lighting = Lighting {
    keyboard: Keyboard::SavedBank {
        effect_query_length: 4,
    },
    effects: ALL_EFFECTS,
    frame: Some(PADDED_FRAME),
    layout: Some("openblade.razer.rz09-0530.keyboard.6x16.v1"),
    ..SAVED_BANK
};
/// One color for the whole keyboard, and no Wave.
pub(super) const RZ09_0328: Lighting = Lighting {
    keyboard: Keyboard::SingleZone,
    effects: &[Off, Static, Spectrum, Breathing],
    observed_effects: &[Off, Static, Spectrum, Breathing],
    breathing: BreathingColors::RandomOrSingle,
    ..BRIGHTNESS
};
pub(super) const RZ09_0484: Lighting = Lighting {
    effects: ALL_EFFECTS,
    observed_effects: &[
        Off,
        Static,
        Spectrum,
        Breathing,
        Reactive,
        Tidal,
        Starlight,
        Wave,
        Wheel,
        Ripple,
        AmbientAwareness,
        AudioMeter,
        Fire,
    ],
    logo_storage: Some(0),
    layout: Some("openblade.razer.rz09-0484.keyboard.6x16.v1"),
    ..SAVED_BANK
};
pub(super) const RZ09_0508: Lighting = BRIGHTNESS_AND_LOGO;
pub(super) const RZ09_0510: Lighting = Lighting {
    effects: &[Off, Breathing, Wave],
    ..MCU_EXTENDED
};
pub(super) const RZ09_0509: Lighting = Lighting {
    effects: &[Off, Static, Breathing, Wave],
    ..MCU_EXTENDED
};
pub(super) const RZ09_0529: Lighting = Lighting {
    effects: ALL_EFFECTS,
    // Six keyboard rows and the vapor chamber row.
    frame: Some(Frame {
        rows: 7,
        columns: 19,
        row_length: 61,
        fixed_transaction: false,
        selection: FrameSelection::Extended,
    }),
    vapor_chamber_and_touchpad: true,
    layout: Some("openblade.razer.rz09-0529.keyboard.6x19.v1"),
    ..MCU_EXTENDED
};
pub(super) const RZ09_0370: Lighting = WITHOUT_READBACK;
pub(super) const RZ09_0427: Lighting = MCU_STANDARD;
/// No Static, and no logo control.
pub(super) const RZ09_0421: Lighting = Lighting {
    effects: &[
        Off,
        Spectrum,
        Breathing,
        Tidal,
        Starlight,
        Wave,
        Wheel,
        AmbientAwareness,
        AudioMeter,
        Fire,
    ],
    logo_storage: None,
    ..MCU_STANDARD
};
pub(super) const RZ09_0423: Lighting = MCU_STANDARD;
pub(super) const RZ09_0287: Lighting = BRIGHTNESS_AND_LOGO;
pub(super) const RZ09_0313: Lighting = WITHOUT_READBACK;
pub(super) const RZ09_0314: Lighting = BRIGHTNESS_AND_LOGO;
pub(super) const RZ09_0409: Lighting = WITHOUT_READBACK;
pub(super) const RZ09_0406: Lighting = WITHOUT_READBACK;
pub(super) const RZ09_0330: Lighting = BRIGHTNESS_AND_LOGO;
pub(super) const RZ09_0351: Lighting = BRIGHTNESS;
pub(super) const RZ09_0369: Lighting = BRIGHTNESS;
pub(super) const RZ09_0301: Lighting = MCU_STANDARD;
pub(super) const RZ09_0300: Lighting = BRIGHTNESS;
pub(super) const RZ09_03135: Lighting = WITHOUT_READBACK_OR_LOGO;
pub(super) const RZ09_0329: Lighting = WITHOUT_READBACK;
pub(super) const RZ09_0368: Lighting = WITHOUT_READBACK;
pub(super) const RZ09_0367: Lighting = WITHOUT_READBACK;
pub(super) const RZ09_0410: Lighting = WITHOUT_WAVE;
pub(super) const RZ09_0485: Lighting = WITHOUT_READBACK_OR_LOGO;
pub(super) const RZ09_0288: Lighting = WITHOUT_READBACK;
pub(super) const RZ09_0270: Lighting = WITHOUT_WAVE;
pub(super) const RZ09_0238_0233: Lighting = WITHOUT_READBACK;
pub(super) const RZ09_0238_0240: Lighting = WITHOUT_READBACK_OR_LOGO;
pub(super) const RZ09_0281: Lighting = STEALTH;
pub(super) const RZ09_0310: Lighting = STEALTH;
pub(super) const RZ09_03102: Lighting = STEALTH;
pub(super) const RZ09_0327: Lighting = STEALTH;
pub(super) const RZ09_0582: Lighting = Lighting {
    logo_storage: Some(1),
    ..WITHOUT_READBACK
};
