//! The Hid stage's pure rules: managed `ParsePresentHidPaths`,
//! `FanStopModelContract.IsTargetHidPath`, `ControlHid` and the HID part of
//! `So6120ServiceModelAdmission.Assess`.
//!
//! The stage enumerates present HID interfaces, keeps those whose path names
//! the contract's exact `VID`/`PID`, and reads each one's identity through a
//! zero-access open. Admission needs every kept candidate to report the
//! contract's vendor and product, and exactly one of them to be the control
//! collection. An unopenable candidate stays in the list so that one good
//! collection cannot turn an incomplete inspection into uniqueness. The
//! enumeration and the zero-access open are a later slice's reader; here
//! they are the injected [`HidSource`].

use super::super::contract::Contract;
use super::SourceError;
use std::string::String;
use std::vec::Vec;

/// Managed `MaxHidListCharacters`: the largest interface list read, in
/// UTF-16 code units.
pub const MAX_HID_LIST_CHARACTERS: usize = 128 * 1024;

/// Managed `HidHandleIdentity`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HidIdentity {
    pub vendor_id: u16,
    pub product_id: u16,
    pub usage_page: u16,
    pub usage: u16,
    pub feature_report_byte_length: u16,
    /// The HID firmware version: device metadata, never compared. Exact
    /// RZ09-0581 units report a nonzero one.
    pub version_number: u16,
}

impl HidIdentity {
    /// Managed `FanStopModelContract.MatchesHid` since 59e98a48: the
    /// contract's control collection by vendor, product, usage page, usage
    /// and feature report length. The version is ignored.
    pub const fn is_control(&self, contract: &Contract) -> bool {
        let control = control_hid(contract);
        self.vendor_id == control.vendor_id
            && self.product_id == control.product_id
            && self.usage_page == control.usage_page
            && self.usage == control.usage
            && self.feature_report_byte_length == control.feature_report_byte_length
    }
}

/// Managed `So6120HidMetadata`: an interface path and, when the zero-access
/// open succeeded, its identity; otherwise the open's Win32 error.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HidCandidate {
    pub path: String,
    pub identity: Option<HidIdentity>,
    pub open_error: Option<i32>,
}

/// One zero-access identity probe of an interface path.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HidProbe {
    Identity(HidIdentity),
    OpenFailed(i32),
}

/// The reads the Hid stage performs. A failed enumeration or identity read
/// fails the stage; a failed open is recorded on its candidate.
pub trait HidSource {
    fn present_paths(&self) -> Result<Vec<String>, SourceError>;
    fn probe(&self, path: &str) -> Result<HidProbe, SourceError>;
}

/// Managed `ControlHid`: the contract's control collection.
pub const fn control_hid(contract: &Contract) -> HidIdentity {
    HidIdentity {
        vendor_id: contract.vendor_id(),
        product_id: contract.product_id(),
        usage_page: 0x0001,
        usage: 0x0002,
        feature_report_byte_length: 91,
        version_number: 0,
    }
}

/// Managed `IsTargetHidPath`: `\\?\hid#vid_VVVV&pid_PPPP` (any case),
/// followed by `&` or `#`.
pub fn is_target_hid_path(contract: &Contract, path: &str) -> bool {
    let prefix = std::format!(
        r"\\?\hid#vid_{:04x}&pid_{:04x}",
        contract.vendor_id(),
        contract.product_id()
    );
    // The prefix is ASCII, so a match covers whole characters only.
    path.len() > prefix.len()
        && path.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
        && matches!(path.as_bytes()[prefix.len()], b'&' | b'#')
}

/// Managed `ParsePresentHidPaths`: a `MULTI_SZ` of at least one terminator.
/// `None` where managed throws: no final empty string, an empty string
/// before the end, or (native only) a path that is not valid UTF-16.
pub fn parse_present_hid_paths(mut buffer: &[u16]) -> Option<Vec<String>> {
    let mut paths = Vec::new();
    while !buffer.is_empty() {
        match buffer.iter().position(|&unit| unit == 0) {
            Some(0) if buffer.iter().all(|&unit| unit == 0) => return Some(paths),
            Some(end) if end > 0 => {
                paths.push(String::from_utf16(&buffer[..end]).ok()?);
                buffer = &buffer[end + 1..];
            }
            _ => return None,
        }
    }
    None
}

/// Managed's list-size rule: a non-empty list within the bound.
pub const fn list_size_admitted(size: usize) -> bool {
    size != 0 && size <= MAX_HID_LIST_CHARACTERS
}

/// Managed `ReadHidMetadata` with the Service's contract: probe every
/// present target path, in order.
pub fn read_candidates(
    source: &dyn HidSource,
    contract: &Contract,
) -> Result<Vec<HidCandidate>, SourceError> {
    let mut candidates = Vec::new();
    for path in source.present_paths()? {
        if !is_target_hid_path(contract, &path) {
            continue;
        }
        let (identity, open_error) = match source.probe(&path)? {
            HidProbe::Identity(identity) => (Some(identity), None),
            HidProbe::OpenFailed(error) => (None, Some(error)),
        };
        candidates.push(HidCandidate {
            path,
            identity,
            open_error,
        });
    }
    Ok(candidates)
}

/// The HID rule of `So6120ServiceModelAdmission.Assess`: at least one
/// candidate, every candidate a target path whose identity names the
/// contract's vendor and product, and exactly one control collection.
pub fn candidates_admitted(contract: &Contract, candidates: &[HidCandidate]) -> bool {
    !candidates.is_empty()
        && candidates.iter().all(|candidate| {
            is_target_hid_path(contract, &candidate.path)
                && candidate.identity.is_some_and(|hid| {
                    hid.vendor_id == contract.vendor_id() && hid.product_id == contract.product_id()
                })
        })
        && candidates
            .iter()
            .filter(|candidate| {
                candidate
                    .identity
                    .is_some_and(|hid| hid.is_control(contract))
            })
            .count()
            == 1
}
