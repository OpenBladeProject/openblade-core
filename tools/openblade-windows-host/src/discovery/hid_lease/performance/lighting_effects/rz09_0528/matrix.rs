//! The RZ09-0528 keyboard matrix (`Blade16AmdKeyboardLightingLayout`,
//! `Rz090528RegionalFrameProjection` and `Rz090528MatrixRowProtocol.EncodeRow`):
//! the exact-model layout maps, the projection of the logical canvas onto the
//! physical slots, and one frame's six payload rows as plain bytes.
use super::super::super::lighting_layout::{Source, SourceMaps};
use openblade_protocol::lighting::matrix::{
    COLUMNS, KeyboardLayout, MatrixFrame, RegionalProjection, SLOT_COUNT,
};
use std::sync::OnceLock;

/// Managed `CanvasHoleSlots`: the canvas slots without a key. The layout loader
/// compares them with the model's own canvas table.
pub(super) const CANVAS_HOLES: [usize; 16] = [
    0, 17, 31, 34, 48, 51, 64, 65, 68, 70, 81, 82, 85, 89, 92, 93,
];
/// The slots managed's `IsCanvasPulseSlot` refuses: the holes that stand for no
/// regional key, and 94. Right Alt is slot 91 on this canvas, so no key owns 94.
pub(super) const PULSE_REFUSED: [usize; 11] = [0, 17, 34, 51, 65, 68, 81, 85, 89, 92, 94];

const ROWS: usize = SLOT_COUNT / COLUMNS;
/// Managed `RowPayloadLength`.
const ROW_LENGTH: usize = 4 + COLUMNS * 3;

const SOURCE: Source = Source {
    fixture: include_bytes!(
        "../../../../../../../../src/OpenBlade.Contracts/Fixtures/Blade16AmdKeyboardLightingLayout.json"
    ),
    sha256: "F8F0BA8D85804187B3B063363460BC3E867BC1A147D9AE2895970A62DE1A1013",
    model: "RZ09-0528",
    device: (0x1532, 0x02C6),
    image_length: 59420,
    image_sha256: "371c590b86e578720a063bd2e1ee6795a233dfb54dc09613472e4cfbe4d648c1",
    table_offsets: [0xB169, 0xB739, 0xBBD9, 0xC5E1, 0xCB09, 0xCFD9],
    canvas_table: 0xB169,
    stored_byte: 0x1000_17F0,
    selection: expected_selection,
    canvas_holes: CANVAS_HOLES,
    union_holes: [0, 17, 34, 51, 65, 68, 81, 85, 92],
    // The canvas keeps Right Alt at 91, where the table has a Space
    // placeholder the firmware renderer skips, and gives 94 no key.
    canvas_keys: &[(91, 0xE6), (94, 0)],
};

/// Managed `ExpectedSelection`.
fn expected_selection(id: u8) -> [u64; 4] {
    match id {
        0 | 1 | 5 | 11 => [0x5B94, 0xB169, 0xAFF1, 47],
        8 => [0x5BC0, 0xBBD9, 0xBA69, 46],
        9 => [0x5BA4, 0xB739, 0xB499, 84],
        7 => [0x5C06, 0xCB09, 0xC911, 63],
        12 => [0x5BD0, 0xCFD9, 0xCE39, 52],
        3 => [0x5BFA, 0xC5E1, 0xC429, 55],
        4 => [0x5BEE, 0xC5E1, 0xC251, 59],
        14 | 16 => [0x5BE2, 0xC5E1, 0xC091, 56],
        _ => [0x5C16, 0xC5E1, 0xBF09, 49],
    }
}

/// The verified maps, or `None` when the fixture fails any check.
pub(super) fn source_maps() -> Option<KeyboardLayout<'static>> {
    static MAPS: OnceLock<Option<SourceMaps>> = OnceLock::new();
    MAPS.get_or_init(|| SOURCE.load())
        .as_ref()
        .map(SourceMaps::layout)
}

pub(super) fn is_hole(slot: usize) -> bool {
    CANVAS_HOLES.contains(&slot)
}

/// The physical map one session's keyboard layout byte selects.
pub(super) struct Projection(RegionalProjection);

impl Projection {
    pub(super) fn new(layout: u8) -> Option<Self> {
        Some(Self(RegionalProjection::new(&source_maps()?, layout)))
    }

    /// The payload rows of `canvas` in this layout: a four-byte address, then
    /// the row's colors.
    pub(super) fn rows(&self, canvas: &MatrixFrame) -> [[u8; ROW_LENGTH]; ROWS] {
        let frame = self.0.project(canvas);
        let mut rows = [[0; ROW_LENGTH]; ROWS];
        for (index, row) in rows.iter_mut().enumerate() {
            row[..4].copy_from_slice(&[0xFF, index as u8, 0x00, COLUMNS as u8 - 1]);
            for column in 0..COLUMNS {
                let color = frame.slots()[index * COLUMNS + column];
                let at = 4 + column * 3;
                row[at..at + 3].copy_from_slice(&[color.red, color.green, color.blue]);
            }
        }
        rows
    }
}
