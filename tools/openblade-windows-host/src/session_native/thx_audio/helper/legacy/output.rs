//! Managed `WindowsThxActiveOutput.ReadExactDefaultOutputId`: the legacy
//! service's output must be the active default render output, with the
//! requested endpoint's form factor, below the exact profile's codec.
use super::super::super::admission::{Profile, matches_codec, windows::hardware_ids};
use super::super::super::wire::Endpoint;
use super::super::system_effects::render_endpoint_guid;

/// `CR_NO_SUCH_VALUE`: an intermediate software node without hardware IDs.
const NO_SUCH_VALUE: u32 = 0x25;
/// Managed `HasExactEndpointCodec`'s ancestry bound.
const MAXIMUM_DEPTH: usize = 8;

/// The default render output's endpoint ID and form factor (managed
/// `ReadDefaultOutput`), when there is one.
pub(crate) struct DefaultOutput {
    pub(crate) id: String,
    pub(crate) form_factor: Option<u32>,
}

/// The configuration manager reads of `HasExactEndpointCodec`.
pub(crate) trait Devnodes {
    /// `CM_Locate_DevNode` of a present device instance, `None` on failure.
    fn locate(&self, instance_id: &str) -> Option<u32>;
    /// `CM_Get_Parent`, `None` on failure.
    fn parent(&self, node: u32) -> Option<u32>;
    /// `CM_Get_DevNode_Property(DEVPKEY_Device_HardwareIds)` into a
    /// 64 KiB buffer: its type and bytes, or the failing `CONFIGRET`.
    fn hardware_ids(&self, node: u32) -> Result<(u32, Vec<u8>), u32>;
}

/// Managed `ClassifyLegacyFormFactor` over `EndpointFormFactor`: line-level,
/// HDMI, S/PDIF and unknown renderers cannot stand in for the selected
/// speakers or headphones.
pub(crate) fn classify_form_factor(value: Option<u32>) -> Option<Endpoint> {
    match value? {
        1 => Some(Endpoint::Speakers),
        3 | 5 => Some(Endpoint::Headphones),
        _ => None,
    }
}

/// Managed `ReadExactDefaultOutputId`.
pub(crate) fn exact_default_output(
    output: Option<DefaultOutput>,
    profile: &Profile,
    endpoint: Endpoint,
    devnodes: &impl Devnodes,
) -> Result<Option<String>, &'static str> {
    let Some(output) = output else {
        return Ok(None);
    };
    if classify_form_factor(output.form_factor) != Some(endpoint) {
        return Ok(None);
    }
    Ok(has_exact_endpoint_codec(devnodes, &output.id, profile)?.then_some(output.id))
}

/// Managed `HasExactEndpointCodec`: the render endpoint's devnode has the
/// profile's exact codec among its first eight ancestors. A missing
/// property continues the walk; any other failure ends it unmatched, and a
/// malformed property is an `InvalidDataException`.
pub(crate) fn has_exact_endpoint_codec(
    devnodes: &impl Devnodes,
    endpoint_id: &str,
    profile: &Profile,
) -> Result<bool, &'static str> {
    if render_endpoint_guid(endpoint_id).is_none() {
        return Ok(false);
    }
    let Some(mut node) = devnodes.locate(&format!(r"SWD\MMDEVAPI\{endpoint_id}")) else {
        return Ok(false);
    };
    for _ in 0..MAXIMUM_DEPTH {
        let Some(parent) = devnodes.parent(node) else {
            return Ok(false);
        };
        node = parent;
        match devnodes.hardware_ids(node) {
            Ok((kind, value)) => {
                let ids = hardware_ids(&value, kind).map_err(|fault| fault.type_name())?;
                if matches_codec(profile, ids.iter().map(String::as_str)) {
                    return Ok(true);
                }
            }
            Err(NO_SUCH_VALUE) => (),
            Err(_) => return Ok(false),
        }
    }
    Ok(false)
}
