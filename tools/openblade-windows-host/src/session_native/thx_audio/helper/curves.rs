//! Managed `ThxAudioHelperCommand.FactoryCurves`: the vendor's factory
//! equalizer curves per model and output, published with a read only where
//! writes are admitted, in managed's preset order.
//!
//! Sources, as managed records them: product 736 (RZ09-0581) module 26061
//! `DEFAULTPROFILE` (original cache SHA-256
//! 91B8536142593F30F4AD9A53B7EEC701613C7B2E35D689479734976B65DFD9D0,
//! extracted source SHA-256
//! 33E76F7E3FDEDD58740B2BB1CE1712E69D6E5366E4267C299F08A19DA7B20201), and
//! the RZ09-0528 (product 710, main SHA-256
//! 201541BA7E521BB4B161CFCD077BC95EA2577BFFC37B3452D1CCBFB57A57F626) and
//! RZ09-0530 (product 709, main SHA-256
//! CC8E0EFD2B37F1ED5AF6C8CC8C3AB1327B9502927DC05F20EE7465486AB006F1) speaker
//! seeds. Their headphone seeds are byte-identical to product 736's.
use super::super::wire::{Endpoint, PresetCurve};
use super::vendor_json::INVALID;

type Curves = [(&'static str, &'static [f64]); 5];

const RZ09_0581_SPEAKERS: Curves = [
    ("game", &[1.0, 2.0, 4.0, 5.0, 1.0, -1.0, -4.0]),
    ("movie", &[3.0, -3.0, -4.0, 4.0, 5.0, 4.0, 2.0]),
    ("music", &[2.0, 0.0, 0.0, 3.0, 4.0, 3.0, 1.0]),
    ("voice", &[-4.0, 0.0, 3.0, 6.0, 5.0, 1.0, -6.0]),
    ("custom", &[0.0; 7]),
];

const RZ09_0528_SPEAKERS: Curves = [
    ("game", &[-1.0, 1.0, 3.0, 4.0, 0.0, -3.0, -6.0]),
    ("movie", &[2.0, -4.0, -5.0, 3.0, 4.0, 3.0, -1.0]),
    ("music", &[1.0, -1.0, -1.0, 2.0, 3.0, 2.0, 0.0]),
    ("voice", &[-5.0, -1.0, 2.0, 5.0, 4.0, 0.0, -7.0]),
    ("custom", &[0.0; 7]),
];

const RZ09_0530_SPEAKERS: Curves = [
    ("game", &[-1.0, 2.0, 3.0, 4.0, 0.0, -2.0, -4.0]),
    ("movie", &[2.0, -4.0, -4.0, 3.0, 4.0, 3.0, 0.0]),
    ("music", &[2.0, -3.0, -1.0, 2.0, 3.0, 2.0, 1.0]),
    ("voice", &[-4.0, -1.0, 2.0, 5.0, 4.0, -1.0, -6.0]),
    ("custom", &[0.0; 7]),
];

const HEADPHONES: Curves = [
    (
        "game",
        &[-5.0, -5.0, -4.0, -3.0, -1.0, 2.0, 4.0, 4.0, 3.0, 2.0],
    ),
    (
        "movie",
        &[4.0, 4.0, 3.0, -4.0, -5.0, -1.0, 3.0, 5.0, 3.0, 2.0],
    ),
    ("music", &[1.0, 1.0, 1.0, 0.0, 0.0, 2.0, 3.0, 3.0, 2.0, 1.0]),
    (
        "voice",
        &[-12.0, -6.0, 4.0, 4.0, 4.0, 3.0, 0.0, 2.0, 4.0, -12.0],
    ),
    ("custom", &[0.0; 10]),
];

/// The curves for one output of an admitted V4 model. RZ09-0581 speakers
/// show seven bands; the other speakers carry three leading zero bands.
pub(super) fn factory(
    endpoint: Endpoint,
    model_number: &str,
) -> Result<Vec<PresetCurve>, &'static str> {
    let (curves, leading_zeros) = match (endpoint, model_number) {
        (Endpoint::Headphones, _) => (&HEADPHONES, 0),
        (Endpoint::Speakers, "RZ09-0581") => (&RZ09_0581_SPEAKERS, 0),
        (Endpoint::Speakers, "RZ09-0528") => (&RZ09_0528_SPEAKERS, 3),
        (Endpoint::Speakers, "RZ09-0530") => (&RZ09_0530_SPEAKERS, 3),
        // Managed: "The THX model is unsupported."
        (Endpoint::Speakers, _) => return Err(INVALID),
    };
    Ok(curves
        .iter()
        .map(|(preset_id, gains)| PresetCurve {
            preset_id: (*preset_id).to_owned(),
            gains_db: std::iter::repeat_n(0.0, leading_zeros)
                .chain(gains.iter().copied())
                .collect(),
        })
        .collect())
}
