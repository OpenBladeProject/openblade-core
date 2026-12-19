//! The primary display sampled into a 17 by 6 grid: managed
//! `WindowsAmbientScreenSampler`.
//!
//! One `StretchBlt` with halftone filtering shrinks the chosen region of the
//! primary display into a 17 by 6 top-down DIB section, which holds one pixel
//! per keyboard slot. The sampler owns its memory device context and bitmap
//! until it is dropped, and a failed capture leaves it usable.
#![allow(unsafe_code)]

use std::{ffi::c_void, ptr::null_mut};

use windows_sys::Win32::{
    Foundation::GetLastError,
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, GdiFlush, GetDC, HALFTONE, HBITMAP, HDC, HGDIOBJ, ReleaseDC,
        SRCCOPY, SelectObject, SetBrushOrgEx, SetStretchBltMode, StretchBlt,
    },
    UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN},
};

/// Slots across the keyboard.
pub const COLUMNS: usize = 17;
/// Slot rows.
pub const ROWS: usize = 6;
/// Managed `AmbientLightingFrame.SlotCount`.
pub const SLOTS: usize = ROWS * COLUMNS;
/// Managed `AmbientLightingFrame.RgbByteCount`.
pub const RGB_BYTES: usize = SLOTS * 3;
const BGRA_BYTES: usize = SLOTS * 4;

/// `ERROR_INVALID_DATA` and `ERROR_GEN_FAILURE`: the failures managed raises
/// as exceptions of its own rather than from a Win32 call.
const ERROR_INVALID_DATA: u32 = 13;
const ERROR_GEN_FAILURE: u32 = 31;

/// Managed `AmbientAwarenessRegion`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Region {
    Full,
    Left,
    Top,
    Right,
    Bottom,
}

/// The source rectangle of a capture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Crop {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Region {
    /// A defined managed wire value.
    pub fn from_wire(value: i32) -> Option<Self> {
        Some(match value {
            0 => Self::Full,
            1 => Self::Left,
            2 => Self::Top,
            3 => Self::Right,
            4 => Self::Bottom,
            _ => return None,
        })
    }

    /// Managed `Crop`: the half of the display the region names, never empty.
    pub fn crop(self, width: i32, height: i32) -> Crop {
        let (x, y, width, height) = match self {
            Self::Full => (0, 0, width, height),
            Self::Left => (0, 0, (width / 2).max(1), height),
            Self::Top => (0, 0, width, (height / 2).max(1)),
            Self::Right => (width / 2, 0, (width - width / 2).max(1), height),
            Self::Bottom => (0, height / 2, width, (height - height / 2).max(1)),
        };
        Crop {
            x,
            y,
            width,
            height,
        }
    }
}

/// Managed `AmbientFrameMapper.FromBgra32` without the layout holes, which the
/// caller owns: each BGRA pixel becomes its RGB bytes.
pub fn rgb_from_bgra(bgra: &[u8; BGRA_BYTES]) -> [u8; RGB_BYTES] {
    let mut rgb = [0; RGB_BYTES];
    let (pixels, _) = bgra.as_chunks::<4>();
    let (slots, _) = rgb.as_chunks_mut::<3>();
    for (pixel, slot) in pixels.iter().zip(slots) {
        *slot = [pixel[2], pixel[1], pixel[0]];
    }
    rgb
}

struct MemoryDc(HDC);

impl Drop for MemoryDc {
    fn drop(&mut self) {
        // SAFETY: a device context this wrapper created and owns.
        unsafe { DeleteDC(self.0) };
    }
}

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: a bitmap this wrapper created, no longer selected into a context.
        unsafe { DeleteObject(self.0) };
    }
}

pub struct Sampler {
    // Dropped in this order after `Drop` deselects the bitmap: the bitmap
    // goes before the context it was selected into.
    bitmap: Bitmap,
    context: MemoryDc,
    previous: HGDIOBJ,
    bits: *const u8,
}

fn last_error() -> u32 {
    // SAFETY: reads this thread's last error.
    unsafe { GetLastError() }
}

impl Sampler {
    /// Create the memory context and the 17 by 6 sample buffer, failing with
    /// the Win32 error of the step that failed.
    pub fn open() -> Result<Self, u32> {
        // SAFETY: a null context asks for one compatible with the screen.
        let context = unsafe { CreateCompatibleDC(null_mut()) };
        if context.is_null() {
            return Err(last_error());
        }
        let context = MemoryDc(context);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: COLUMNS as i32,
                biHeight: -(ROWS as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = null_mut();
        // SAFETY: a valid context and header; Windows owns the pixel memory
        // for the life of the bitmap.
        let bitmap =
            unsafe { CreateDIBSection(context.0, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0) };
        if bitmap.is_null() || bits.is_null() {
            let code = last_error();
            if !bitmap.is_null() {
                drop(Bitmap(bitmap));
            }
            return Err(code);
        }
        let bitmap = Bitmap(bitmap);
        // SAFETY: both handles are live and owned here.
        let previous = unsafe { SelectObject(context.0, bitmap.0) };
        if previous.is_null() || previous as isize == -1 {
            return Err(last_error());
        }
        // SAFETY: the context is live; neither call reports a failure that matters.
        unsafe {
            SetStretchBltMode(context.0, HALFTONE);
            SetBrushOrgEx(context.0, 0, 0, null_mut());
        }
        Ok(Self {
            bitmap,
            context,
            previous,
            bits: bits.cast_const().cast(),
        })
    }

    /// The RGB bytes of the grid for `region`, slot by slot, every slot
    /// included. The Win32 error of the call that failed otherwise.
    pub fn capture(&mut self, region: Region) -> Result<[u8; RGB_BYTES], u32> {
        // SAFETY: plain metric reads.
        let (width, height) =
            unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        if width <= 0 || height <= 0 {
            return Err(ERROR_INVALID_DATA);
        }
        let crop = region.crop(width, height);
        // SAFETY: a null window asks for the whole screen's context.
        let screen = unsafe { GetDC(null_mut()) };
        if screen.is_null() {
            return Err(last_error());
        }
        // SAFETY: both contexts are live; the screen context is released below.
        let blitted = unsafe {
            StretchBlt(
                self.context.0,
                0,
                0,
                COLUMNS as i32,
                ROWS as i32,
                screen,
                crop.x,
                crop.y,
                crop.width,
                crop.height,
                SRCCOPY,
            )
        };
        let code = last_error();
        // SAFETY: the context `GetDC` returned.
        unsafe { ReleaseDC(null_mut(), screen) };
        if blitted == 0 {
            return Err(code);
        }
        // A DIB section needs its batch completed before its pixels are read,
        // and a failed batch must not publish stale pixels.
        // SAFETY: no arguments.
        if unsafe { GdiFlush() } == 0 {
            return Err(ERROR_GEN_FAILURE);
        }
        let mut bgra = [0; BGRA_BYTES];
        // SAFETY: `bits` points at `BGRA_BYTES` of pixel memory owned by the
        // bitmap, which lives as long as `self`.
        bgra.copy_from_slice(unsafe { std::slice::from_raw_parts(self.bits, BGRA_BYTES) });
        Ok(rgb_from_bgra(&bgra))
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        // SAFETY: restores the context's original object before the bitmap is deleted.
        unsafe { SelectObject(self.context.0, self.previous) };
        let _ = &self.bitmap;
    }
}
