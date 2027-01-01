//! The guardian's admission readers, as pure decisions over injected
//! sources: managed `So6120WindowsSupervisedMetadata` (its Platform, Host,
//! Smbios, Hid, ConsoleAndPower, Driver and Controllers stages),
//! `So6120SupervisedAdmission.MatchesDriver`, the decisions of
//! `So6120NativeAcquisition.PinDriverFile`, `So6120ServiceModelAdmission`
//! and `So6120ServiceDutyPlatform.Assess` (`OpenBlade.FanStop.Core`,
//! `OpenBlade.FanStop.Guardian`).
//!
//! Every stage reads through a small trait ([`host::HostSource`],
//! [`SmbiosSource`], [`hid::HidSource`], [`SessionSource`],
//! [`driver::DriverSource`], [`ControllerSource`]); the Windows readers live
//! in `openblade-platform-windows` behind its `fan-stop-admission` feature,
//! and tests feed recorded values. Nothing here opens a device.
//!
//! Before a Stop owner exists, [`service::admit_firmware`] picks the exact
//! reviewed contract from the host identity and the boot SMBIOS EC version.
//! [`capture::capture`] then reads each stage in managed's order and
//! attributes any failure to its stage, and [`service::assess`] decides in
//! managed's refusal order. A Service owner repeats capture and assessment
//! before every command: once the driver file is pinned, the boot EC
//! version and the pinned digest are reused (the table is the boot's, and
//! the share-read pin prevents writes), while the platform, host, HID,
//! session and power, driver binding (`ImagePath`, SCM type and status,
//! reparse attribute, DOS target and the pin's length) and controllers are
//! read afresh ([`capture::Stage::fresh_per_submission`]).

pub mod capture;
pub mod driver;
pub mod hid;
pub mod host;
pub mod service;
pub mod smbios;

pub use capture::{ControllerSource, SessionSource, SmbiosSource};

/// A source read that failed, with its HRESULT (managed's
/// `Exception.HResult`; a Win32 error `e` is `0x8007_0000 | e`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SourceError {
    pub code: i32,
}

impl SourceError {
    /// Managed `IOException`'s default HResult (`COR_E_IO`), for a reader
    /// condition that is not a Windows error.
    pub const IO: Self = Self {
        code: 0x8013_1620_u32 as i32,
    };

    /// `HRESULT_FROM_WIN32(error)`.
    pub const fn win32(error: u32) -> Self {
        Self {
            code: if error == 0 {
                0
            } else {
                ((error & 0xFFFF) | 0x8007_0000) as i32
            },
        }
    }
}
