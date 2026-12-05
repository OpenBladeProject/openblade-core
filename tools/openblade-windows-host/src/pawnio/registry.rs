//! How the PawnIO admission's Windows reads decode registry values, as
//! managed `RegistryKey.GetValue` types them. It calls nothing.
use windows_sys::Win32::System::Registry::{REG_EXPAND_SZ, REG_MULTI_SZ, REG_SZ};

fn units(data: &[u8]) -> Vec<u16> {
    data.as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect()
}

/// Managed `RegistryKey.GetValue` as a string: REG_SZ, and REG_EXPAND_SZ,
/// which only managed expands; a service name has no variables. As in .NET,
/// only the one trailing terminator is removed, so an embedded NUL stays in
/// the value and it no longer compares equal.
pub(super) fn text(kind: u32, data: &[u8]) -> Option<String> {
    if kind != REG_SZ && kind != REG_EXPAND_SZ {
        return None;
    }
    let mut units = units(data);
    if units.last() == Some(&0) {
        units.pop();
    }
    Some(String::from_utf16_lossy(&units))
}

/// Managed `RegistryKey.GetValue` as a string array: REG_MULTI_SZ only.
pub(super) fn multi_text(kind: u32, data: &[u8]) -> Option<Vec<String>> {
    if kind != REG_MULTI_SZ {
        return None;
    }
    let mut units = units(data);
    while units.last() == Some(&0) {
        units.pop();
    }
    if units.is_empty() {
        return Some(Vec::new());
    }
    Some(
        units
            .split(|unit| *unit == 0)
            .map(String::from_utf16_lossy)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::{multi_text, text};
    use windows_sys::Win32::System::Registry::{REG_DWORD, REG_EXPAND_SZ, REG_MULTI_SZ, REG_SZ};

    fn bytes(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    /// Managed `GetValue` reads a string only from a string value, and a
    /// string array only from a multi-string.
    #[test]
    fn registry_values_decode_as_managed_reads_them() {
        assert_eq!(text(REG_SZ, &bytes("PawnIO\0")), Some("PawnIO".into()));
        assert_eq!(text(REG_EXPAND_SZ, &bytes("PawnIO")), Some("PawnIO".into()));
        // Managed refuses these service names, so they must not decode to it.
        assert_eq!(
            text(REG_SZ, &bytes("PawnIO\0junk\0")),
            Some("PawnIO\0junk".into())
        );
        assert_eq!(text(REG_SZ, &bytes("PawnIO\0\0")), Some("PawnIO\0".into()));
        assert_eq!(text(REG_SZ, &[]), Some(String::new()));
        assert_eq!(text(REG_MULTI_SZ, &bytes("PawnIO\0\0")), None);
        assert_eq!(text(REG_DWORD, &[1, 0, 0, 0]), None);
        assert_eq!(
            multi_text(REG_MULTI_SZ, &bytes("Root\\PawnIO\0Other\0\0")),
            Some(vec!["Root\\PawnIO".into(), "Other".into()])
        );
        assert_eq!(multi_text(REG_MULTI_SZ, &bytes("\0")), Some(vec![]));
        assert_eq!(multi_text(REG_SZ, &bytes("Root\\PawnIO\0")), None);
    }
}
