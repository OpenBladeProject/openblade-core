//! The Smbios stage: managed `So6120WindowsSupervisedMetadata.ReadReportedEcVersion`
//! and the size rule of `TryReadBootReportedEcVersion`.
//!
//! Windows returns the boot's raw SMBIOS table from the `RSMB` firmware
//! table provider: a `RawSMBIOSData` header (four bytes, then the table
//! length) and the DMTF DSP0134 structures. The EC version is the Type 0
//! (BIOS information) "embedded controller firmware release" bytes at
//! offsets 16h (major) and 17h (minor). It is the platform's report from
//! boot, not a measurement of the running EC code.

/// The `RSMB` provider signature `GetSystemFirmwareTable` takes.
pub const RAW_SMBIOS_PROVIDER: u32 = 0x5253_4D42;
/// Managed `MaxSmbiosBytes`: the largest raw table read.
pub const MAX_SMBIOS_BYTES: usize = 1024 * 1024;

/// Managed `size is < 8 or > MaxSmbiosBytes`: whether a reported table size
/// is read at all.
pub const fn table_size_admitted(size: usize) -> bool {
    size >= 8 && size <= MAX_SMBIOS_BYTES
}

/// The reported EC version as (major, minor), or `None` for a malformed
/// table: a header whose length disagrees, a structure shorter than its
/// four-byte header or longer than the remaining table, an unterminated
/// string set, a second Type 0, a Type 0 too short for the EC fields or
/// reporting `FFh` (not supported), or a table without a four-byte Type 127
/// end-of-table structure.
pub fn reported_ec_version(raw: &[u8]) -> Option<(u16, u16)> {
    if !table_size_admitted(raw.len()) {
        return None;
    }
    let declared = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
    if usize::try_from(declared).ok()? != raw.len() - 8 {
        return None;
    }
    let mut table = &raw[8..];
    let mut version = None;
    while table.len() >= 4 {
        let (kind, length) = (table[0], usize::from(table[1]));
        if length < 4 || length > table.len() {
            return None;
        }
        let terminator = table[length..].windows(2).position(|pair| pair == [0, 0])?;
        if kind == 0 {
            if version.is_some() || length < 0x18 || table[0x16] == 0xFF || table[0x17] == 0xFF {
                return None;
            }
            version = Some((u16::from(table[0x16]), u16::from(table[0x17])));
        }
        if kind == 127 {
            return if length == 4 { version } else { None };
        }
        table = &table[length + terminator + 2..];
    }
    None
}
