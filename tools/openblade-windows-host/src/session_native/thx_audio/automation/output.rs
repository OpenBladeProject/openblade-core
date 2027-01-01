//! Managed `WindowsThxActiveOutput.Classify` and the executable name managed
//! `WindowsThxForegroundSource` reports: the pure halves of the foreground
//! observation, which the Windows sources feed, and the host gate of the
//! output observation.
use super::super::{
    admission::{Backend, Profile},
    wire::Endpoint,
};
use openblade_domain::profile_set::text;

/// The default output's container sentinel for the built-in speakers
/// (`00000000-0000-0000-ffff-ffffffffffff`).
const BUILT_IN_CONTAINER: u128 = 0xffff_ffff_ffff_ffff;
/// Managed `Classify`'s name bound, in UTF-16 code units.
const MAXIMUM_NAME: usize = 1024;
const PRODUCT_NAME: &str = "Realtek Audio Jack";

/// Managed `Classify`: the default render output is the product's Realtek
/// jack output, on the built-in container for the speakers and on any other
/// for headphones.
pub(in crate::session_native::thx_audio) fn classify(
    name: Option<&str>,
    container: Option<u128>,
) -> Option<Endpoint> {
    let name = name.filter(|name| !name.trim().is_empty())?;
    let container = container.filter(|container| *container != 0)?;
    if name.encode_utf16().count() > MAXIMUM_NAME || !product_endpoint(name) {
        return None;
    }
    Some(if container == BUILT_IN_CONTAINER {
        Endpoint::Speakers
    } else {
        Endpoint::Headphones
    })
}

/// Managed `ProductEndpointName`, `\((\d+- )?Realtek Audio Jack.*\)$`: `.`
/// excludes a line feed and `$` also matches before one final line feed.
/// Endpoint numbering is matched in ASCII digits.
fn product_endpoint(name: &str) -> bool {
    let name = name.strip_suffix('\n').unwrap_or(name);
    let Some(inner) = name.strip_suffix(')') else {
        return false;
    };
    inner.match_indices('(').any(|(index, _)| {
        let rest = &inner[index + 1..];
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let rest = match rest[digits..].strip_prefix("- ") {
            Some(numbered) if digits > 0 => numbered,
            _ => rest,
        };
        rest.strip_prefix(PRODUCT_NAME)
            .is_some_and(|tail| !tail.contains('\n'))
    })
}

/// The file name managed reports for a resolved executable path
/// (`Path.GetFileName`), or `None` for a hosted application or a blank name.
pub(in crate::session_native::thx_audio) fn executable_name(path: &str) -> Option<&str> {
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
    // ApplicationFrameHost does not identify the hosted application.
    (!name.trim().is_empty() && !text::same_ordinal_ignoring_case(name, "ApplicationFrameHost.exe"))
        .then_some(name)
}

/// Managed `WindowsThxActiveOutput.Read`'s gate: only an exact V4 host
/// profile has an admitted automatic output contract, so the default output
/// is read only for one. Legacy manual control verifies its output in the
/// helper instead.
pub(in crate::session_native::thx_audio) fn admitted_output(
    host: Option<&Profile>,
    read: impl FnOnce() -> Option<Endpoint>,
) -> Option<Endpoint> {
    (host.map(|profile| profile.backend) == Some(Backend::V4))
        .then(read)
        .flatten()
}
