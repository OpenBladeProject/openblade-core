//! The RZ09-0528 oracle fixtures (`Rz090528WaveWheelOracle`,
//! `Rz090528TidalOracle` and `Rz090528FireOracle`), embedded byte for byte and
//! refused unless their pin and every reviewed identity hold.
use super::{
    super::{
        Loop, Oracle, Tidal, WaveWheel, load_tidal, load_wave_wheel, oracle as document, rgb_frames,
    },
    TICKS_PER_MILLISECOND, is_hole,
};
use openblade_protocol::lighting::matrix::Rgb;
use std::sync::OnceLock;

const TARGET: [&str; 4] = ["RZ09-0528", "1532", "02C6", "2.02"];
const QUICK_EFFECTS: (&str, &str) = (
    "sourceEvidenceId",
    "RZ09-0528-SYNAPSE-QUICK-EFFECTS-ORACLE-20260730",
);
const TEMPLATE_MEMBERS: &[&str] = &["sourceActionId"];

pub(super) const WAVE_WHEEL: Oracle = Oracle {
    sha256: "4A8345CEF4DEF2706D6D2E0B66F9C2ACD49F9564CBBF7AD5A61416A594435B6D",
    role: "SanitizedRz090528WaveWheelMatrixOracle",
    source: QUICK_EFFECTS,
    target: TARGET,
    template_members: TEMPLATE_MEMBERS,
    loops: Loop {
        frames: 25,
        cycle: 1000 * TICKS_PER_MILLISECOND,
        interval: 40 * TICKS_PER_MILLISECOND,
    },
    is_hole,
};
pub(super) const TIDAL: Oracle = Oracle {
    sha256: "B5B5B1DBB4A1292D0C43C06E32E2AAE00834C3095ACAD0C46031536255956A93",
    role: "SanitizedRz090528TidalMatrixOracle",
    source: QUICK_EFFECTS,
    target: TARGET,
    template_members: TEMPLATE_MEMBERS,
    loops: Loop {
        frames: 100,
        cycle: 5000 * TICKS_PER_MILLISECOND,
        interval: 50 * TICKS_PER_MILLISECOND,
    },
    is_hole,
};
/// One template, held in the document itself.
pub(super) const FIRE: Oracle = Oracle {
    sha256: "75C4E4EF09B11DF94840A79B44A6B3778CEF8F0CD2064030E28EF1A71F0378C7",
    role: "SanitizedRz090528FireMatrixOracle",
    source: (
        "sourceEvidenceId",
        "RZ09-0528-SYNAPSE-FULL-MENU-UPPER-ORACLE-20260730",
    ),
    target: TARGET,
    template_members: &[],
    loops: Loop {
        frames: 171,
        cycle: 8550 * TICKS_PER_MILLISECOND,
        interval: 50 * TICKS_PER_MILLISECOND,
    },
    is_hole,
};

pub(super) const WAVE_WHEEL_FIXTURE: &[u8] = include_bytes!(
    "../../../../../../../../src/OpenBlade.Protocol/Fixtures/Rz09_0528_02c6_2_02_WaveWheelOracle.json"
);
pub(super) const TIDAL_FIXTURE: &[u8] = include_bytes!(
    "../../../../../../../../src/OpenBlade.Protocol/Fixtures/Rz09_0528_02c6_2_02_TidalOracle.json"
);
pub(super) const FIRE_FIXTURE: &[u8] = include_bytes!(
    "../../../../../../../../src/OpenBlade.Protocol/Fixtures/Rz09_0528_02c6_2_02_FireOracle.json"
);

pub(super) fn wave_wheel() -> Option<&'static WaveWheel> {
    static ORACLE: OnceLock<Option<WaveWheel>> = OnceLock::new();
    ORACLE
        .get_or_init(|| load_wave_wheel(WAVE_WHEEL_FIXTURE, &WAVE_WHEEL))
        .as_ref()
}

pub(super) fn tidal() -> Option<&'static Tidal> {
    static ORACLE: OnceLock<Option<Tidal>> = OnceLock::new();
    ORACLE
        .get_or_init(|| load_tidal(TIDAL_FIXTURE, &TIDAL))
        .as_ref()
}

pub(super) fn fire() -> Option<&'static [Rgb]> {
    static ORACLE: OnceLock<Option<Vec<Rgb>>> = OnceLock::new();
    ORACLE
        .get_or_init(|| load_fire(FIRE_FIXTURE, &FIRE))
        .as_deref()
}

/// Managed `Rz090528FireOracle.ReadTemplate`: no frame has any blue.
pub(super) fn load_fire(bytes: &[u8], reviewed: &Oracle) -> Option<Vec<Rgb>> {
    let document = document(
        bytes,
        reviewed,
        &[
            "sourceActionId",
            "startupFadeMilliseconds",
            "firstSourceFrame",
            "lastSourceFrame",
            "encoding",
            "uncompressedBytes",
            "data",
        ],
    )?;
    if document["sourceActionId"] != "fire-select"
        || document["startupFadeMilliseconds"] != super::FIRE_STARTUP / TICKS_PER_MILLISECOND
    {
        return None;
    }
    rgb_frames(&document, reviewed).filter(|frames| frames.iter().all(|color| color.blue == 0))
}
