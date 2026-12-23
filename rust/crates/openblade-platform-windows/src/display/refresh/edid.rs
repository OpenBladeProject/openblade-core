//! The EDID formats used by the managed refresh read: detailed timings from
//! the base block, CTA-861 extensions and DisplayID Type 7 blocks, and the
//! base-block vertical range descriptor.

use super::{DISPLAYCONFIG_RATIONAL, DisplayReadError, VerticalRange};

const BLOCK_LENGTH: usize = 128;
const DESCRIPTOR_LENGTH: usize = 18;
/// The four 18-byte descriptors of the base block.
const BASE_DESCRIPTORS: std::ops::Range<usize> = 54..126;
const CTA_EXTENSION_TAG: u8 = 0x02;
const DISPLAY_ID_EXTENSION_TAG: u8 = 0x70;
const HEADER: [u8; 8] = [0, 255, 255, 255, 255, 255, 255, 0];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::display) struct DetailedTiming {
    pub(in crate::display) width: u32,
    pub(in crate::display) height: u32,
    pub(in crate::display) hertz: i32,
    pub(in crate::display) pixel_rate: u64,
    pub(in crate::display) total_width: u32,
    pub(in crate::display) total_height: u32,
}

impl DetailedTiming {
    pub(in crate::display) fn ratios_fit(self) -> bool {
        ratio_fits(self.pixel_rate, u64::from(self.total_width))
            && ratio_fits(
                self.pixel_rate,
                u64::from(self.total_width) * u64::from(self.total_height),
            )
    }
}

fn ratio_fits(numerator: u64, denominator: u64) -> bool {
    rational(numerator, denominator).is_some()
}

/// Managed `DisplayConfigRational.FromRatio`: a ratio is reduced only when a
/// term exceeds the native u32 bounds, so a representable EDID ratio is
/// submitted with its own terms.
pub(in crate::display) fn rational(
    numerator: u64,
    denominator: u64,
) -> Option<DISPLAYCONFIG_RATIONAL> {
    // Native-only refusal of a zero term. The parser cannot produce one: its
    // pixel rate is at least 1 kHz and every total at least 2.
    if numerator == 0 || denominator == 0 {
        return None;
    }
    let (mut numerator, mut denominator) = (numerator, denominator);
    if numerator > u64::from(u32::MAX) || denominator > u64::from(u32::MAX) {
        let (mut divisor, mut remainder) = (numerator, denominator);
        while remainder != 0 {
            (divisor, remainder) = (remainder, divisor % remainder);
        }
        numerator /= divisor;
        denominator /= divisor;
    }
    Some(DISPLAYCONFIG_RATIONAL {
        Numerator: u32::try_from(numerator).ok()?,
        Denominator: u32::try_from(denominator).ok()?,
    })
}

fn checksum(block: &[u8]) -> bool {
    block.iter().copied().fold(0_u8, u8::wrapping_add) == 0
}

pub(in crate::display) fn vertical_range(edid: &[u8]) -> Option<VerticalRange> {
    let base = edid.get(..BLOCK_LENGTH)?;
    if !base.starts_with(&HEADER) || !checksum(base) {
        return None;
    }
    base[BASE_DESCRIPTORS]
        .as_chunks::<DESCRIPTOR_LENGTH>()
        .0
        .iter()
        .find_map(|descriptor| {
            let (minimum, maximum) = (descriptor[5], descriptor[6]);
            (descriptor[..4] == [0, 0, 0, 0xfd] && minimum >= 20 && maximum > minimum).then_some(
                VerticalRange {
                    minimum_hertz: minimum,
                    maximum_hertz: maximum,
                },
            )
        })
}

/// Managed `EdidDetailedTimingParser.Parse`: every admitted timing once,
/// ordered by rounded rate and otherwise as the EDID lists it. A base block
/// with a bad checksum yields nothing; a bad extension is skipped alone.
pub(in crate::display) fn detailed_timings(
    edid: &[u8],
) -> Result<Vec<DetailedTiming>, DisplayReadError> {
    let mut blocks = edid
        .as_chunks::<BLOCK_LENGTH>()
        .0
        .iter()
        .map(<[_; BLOCK_LENGTH]>::as_slice);
    let Some(base) = blocks.next().filter(|block| checksum(block)) else {
        return Ok(Vec::new());
    };
    let mut timings = Vec::new();
    for descriptor in base[BASE_DESCRIPTORS].as_chunks::<DESCRIPTOR_LENGTH>().0 {
        timings.extend(descriptor_timing(descriptor)?);
    }
    for extension in blocks.take(usize::from(base[126])) {
        if !checksum(extension) {
            continue;
        }
        match extension[0] {
            CTA_EXTENSION_TAG => cta_timings(extension, &mut timings)?,
            DISPLAY_ID_EXTENSION_TAG => display_id_timings(extension, &mut timings)?,
            _ => {}
        }
    }
    let mut distinct = Vec::with_capacity(timings.len());
    for timing in timings {
        if !distinct.contains(&timing) {
            distinct.push(timing);
        }
    }
    // Stable: the writer takes the first listed timing of the requested rate.
    distinct.sort_by_key(|timing: &DetailedTiming| timing.hertz);
    Ok(distinct)
}

fn cta_timings(
    extension: &[u8],
    timings: &mut Vec<DetailedTiming>,
) -> Result<(), DisplayReadError> {
    // Byte 2 is the offset of the first detailed timing descriptor. A value
    // inside the four header bytes means the block has none.
    let offset = usize::from(extension[2]);
    if offset < 4 {
        return Ok(());
    }
    // The checksum byte is never part of a descriptor.
    let Some(descriptors) = extension.get(offset..BLOCK_LENGTH - 1) else {
        return Ok(());
    };
    for descriptor in descriptors.as_chunks::<DESCRIPTOR_LENGTH>().0 {
        // A zero pixel clock ends the list; the rest is padding.
        if descriptor[..2] == [0, 0] {
            break;
        }
        timings.extend(descriptor_timing(descriptor)?);
    }
    Ok(())
}

/// An 18-byte detailed timing descriptor. Display descriptors (zero pixel
/// clock) and interlaced timings are not timings the writer may use.
fn descriptor_timing(
    bytes: &[u8; DESCRIPTOR_LENGTH],
) -> Result<Option<DetailedTiming>, DisplayReadError> {
    let pixel_clock = u16::from_le_bytes([bytes[0], bytes[1]]);
    if pixel_clock == 0 || bytes[17] & 0x80 != 0 {
        return Ok(None);
    }
    // Active and blank are 12 bits: a low byte and a nibble of a shared byte.
    let upper = |low: u8, high: u8| u32::from(low) | (u32::from(high) << 8);
    let width = upper(bytes[2], bytes[4] >> 4);
    let horizontal_blank = upper(bytes[3], bytes[4] & 0x0f);
    let height = upper(bytes[5], bytes[7] >> 4);
    let vertical_blank = upper(bytes[6], bytes[7] & 0x0f);
    if width == 0 || height == 0 {
        return Ok(None);
    }
    timing(
        width,
        height,
        u64::from(pixel_clock) * 10_000,
        width + horizontal_blank,
        height + vertical_blank,
    )
}

fn display_id_timings(
    extension: &[u8],
    timings: &mut Vec<DetailedTiming>,
) -> Result<(), DisplayReadError> {
    let mut payload = &extension[5..(5 + usize::from(extension[2])).min(BLOCK_LENGTH - 1)];
    while let [tag, _, length, remaining @ ..] = payload {
        let length = usize::from(*length);
        if length == 0 || length > remaining.len() {
            break;
        }
        let (data, next) = remaining.split_at(length);
        if *tag == 0x22 {
            for bytes in data.as_chunks::<20>().0 {
                timings.extend(type7_timing(bytes)?);
            }
        }
        payload = next;
    }
    Ok(())
}

fn type7_timing(bytes: &[u8; 20]) -> Result<Option<DetailedTiming>, DisplayReadError> {
    if bytes[3] & 0x10 != 0 {
        return Ok(None);
    }
    let word = |offset| u32::from(u16::from_le_bytes([bytes[offset], bytes[offset + 1]])) + 1;
    let pixel_rate = (u64::from(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0])) + 1) * 1000;
    let width = word(4);
    let height = word(12);
    timing(
        width,
        height,
        pixel_rate,
        width + word(6),
        height + word(14),
    )
}

/// Managed `AddTiming`: the rounded rate, admitted from 20 to 1000 Hz.
fn timing(
    width: u32,
    height: u32,
    pixel_rate: u64,
    total_width: u32,
    total_height: u32,
) -> Result<Option<DetailedTiming>, DisplayReadError> {
    let total_pixels = u64::from(total_width) * u64::from(total_height);
    let hertz = (pixel_rate as f64 / total_pixels as f64).round();
    if hertz > f64::from(i32::MAX) {
        return Err(DisplayReadError::RefreshRateOverflow);
    }
    let hertz = hertz as i32;
    Ok((20..=1000).contains(&hertz).then_some(DetailedTiming {
        width,
        height,
        hertz,
        pixel_rate,
        total_width,
        total_height,
    }))
}
