//! Managed `WindowsThxActiveOutput.ReadSystemEffectsDisabled`: whether
//! Windows bypasses the APOs of the default output when that output is the
//! requested THX endpoint of this product. Advisory only; every failure is
//! `None`, and a stored THX switch never overrides it.
use super::super::wire::Endpoint;

/// The default render output's identity and THX properties.
pub(super) struct Output<'a> {
    pub(super) id: &'a str,
    pub(super) thx_product: Option<&'a str>,
    pub(super) thx_endpoint: Option<&'a str>,
}

/// `{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5`, the endpoint's
/// `PKEY_AudioEndpoint_Disable_SysFx` value under its FxProperties key.
pub(super) const VALUE: &str = "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5";

/// The output's FxProperties key, when it is the requested endpoint of
/// `product_id`. `read` returns the value's REG_DWORD, if it is one.
pub(super) fn disabled(
    output: Option<Output<'_>>,
    product_id: &str,
    endpoint: Endpoint,
    read: impl FnOnce(&str) -> Option<i32>,
) -> Option<bool> {
    let output = output?;
    let role = match endpoint {
        Endpoint::Speakers => "speakers",
        Endpoint::Headphones => "headphones",
    };
    if output.thx_product != Some(product_id) || output.thx_endpoint != Some(role) {
        return None;
    }
    let id = render_endpoint_guid(output.id)?;
    let key = format!(
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render\{id}\FxProperties"
    );
    // Managed `ParseSystemEffectsDisabled`.
    match read(&key)? {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

/// Managed `TryGetRenderEndpointId`: the GUID of a render endpoint ID, in
/// managed `Guid.ToString("B")` form (braced, lowercase).
pub(super) fn render_endpoint_guid(id: &str) -> Option<String> {
    let guid = id.strip_prefix("{0.0.0.00000000}.")?;
    let bytes = guid.as_bytes();
    let valid = bytes.len() == 38
        && bytes[0] == b'{'
        && bytes[37] == b'}'
        && bytes[1..37]
            .iter()
            .enumerate()
            .all(|(index, byte)| match index {
                8 | 13 | 18 | 23 => *byte == b'-',
                _ => byte.is_ascii_hexdigit(),
            });
    valid.then(|| guid.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "{0.0.0.00000000}.{6F1B6A0E-3C2D-4E5F-8A9B-0C1D2E3F4A5B}";

    fn output(product: Option<&'static str>, endpoint: Option<&'static str>) -> Output<'static> {
        Output {
            id: ID,
            thx_product: product,
            thx_endpoint: endpoint,
        }
    }

    #[test]
    fn only_the_requested_endpoint_of_this_product_is_read() {
        let key = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render\{6f1b6a0e-3c2d-4e5f-8a9b-0c1d2e3f4a5b}\FxProperties";
        let read = |expected: i32| {
            move |path: &str| {
                assert_eq!(path, key);
                Some(expected)
            }
        };
        let speakers = || Some(output(Some("rznb12"), Some("speakers")));
        assert_eq!(
            disabled(speakers(), "rznb12", Endpoint::Speakers, read(1)),
            Some(true)
        );
        assert_eq!(
            disabled(speakers(), "rznb12", Endpoint::Speakers, read(0)),
            Some(false)
        );
        assert_eq!(
            disabled(speakers(), "rznb12", Endpoint::Speakers, read(2)),
            None
        );
        assert_eq!(
            disabled(speakers(), "rznb12", Endpoint::Speakers, |_| None),
            None
        );
        let unread = |_: &str| -> Option<i32> { panic!("not this output") };
        assert_eq!(
            disabled(speakers(), "rznb12", Endpoint::Headphones, unread),
            None
        );
        assert_eq!(
            disabled(speakers(), "rznb11", Endpoint::Speakers, unread),
            None
        );
        assert_eq!(
            disabled(speakers(), "RZNB12", Endpoint::Speakers, unread),
            None
        );
        let headphones = Some(output(Some("rznb12"), Some("headphones")));
        assert_eq!(
            disabled(headphones, "rznb12", Endpoint::Headphones, read(1)),
            Some(true)
        );
        assert_eq!(
            disabled(
                Some(output(None, Some("speakers"))),
                "rznb12",
                Endpoint::Speakers,
                unread
            ),
            None
        );
        assert_eq!(disabled(None, "rznb12", Endpoint::Speakers, unread), None);
    }

    #[test]
    fn a_render_endpoint_id_has_the_render_prefix_and_a_braced_guid() {
        assert_eq!(
            render_endpoint_guid(ID).as_deref(),
            Some("{6f1b6a0e-3c2d-4e5f-8a9b-0c1d2e3f4a5b}")
        );
        for id in [
            "{0.0.1.00000000}.{6F1B6A0E-3C2D-4E5F-8A9B-0C1D2E3F4A5B}",
            "{0.0.0.00000000}.6F1B6A0E-3C2D-4E5F-8A9B-0C1D2E3F4A5B",
            "{0.0.0.00000000}.{6F1B6A0E-3C2D-4E5F-8A9B-0C1D2E3F4A5}",
            "{0.0.0.00000000}.{6F1B6A0E-3C2D-4E5F-8A9B-0C1D2E3F4A5G}",
            "{0.0.0.00000000}.{6F1B6A0E 3C2D-4E5F-8A9B-0C1D2E3F4A5B}",
            "{0.0.0.00000000}.{6F1B6A0E-3C2D-4E5F-8A9B-0C1D2E3F4A5B} ",
        ] {
            assert_eq!(render_endpoint_guid(id), None, "{id}");
        }
    }
}
