//! Managed `FanStopFirmwareAvailability.Read`
//! (`OpenBlade.Service/FanStopFirmwareAvailability.cs:27-58`): whether a
//! reviewed Fan Stop contract exists for this host and its running EC
//! firmware, as the guardian client's `availability` reports it.
//!
//! The decision is separate from the static source evidence and grants no
//! hardware authority. It reads the host identity from the registry and the
//! EC version from the boot SMBIOS table through the guardian's own sources
//! (`openblade_domain::fan_stop::admission`); it opens no device.
//!
//! The client owns the cache: managed keeps a result for 5 s and reads
//! afresh before it reserves an owner
//! (`fan_stop_client::GuardianClient::availability`), so this reads on every
//! call and never latches a failed read.
use openblade_domain::fan_stop::admission::{
    SmbiosSource,
    host::HostSource,
    service::{capture_firmware, current_host_contract, matches_host},
};
use openblade_domain::fan_stop::contract::Contract;
use openblade_windows_host::fan_stop_client::{Availability, UnavailableReason};

/// Managed's texts.
const NO_MODEL: &str = "Fan Stop is unavailable: no reviewed model matches the current host.";
const METADATA_UNAVAILABLE: &str = "Fan Stop is unavailable: firmware compatibility metadata could not be read. Availability will be checked again.";

fn unvalidated(message: impl Into<String>) -> Availability {
    Availability {
        reason: UnavailableReason::RecoveryNotValidated,
        message: Some(message.into()),
    }
}

/// The availability of Fan Stop on the host `host` and `smbios` read, for a
/// process that is x64 when `process_x64`.
// The native composition supplies the Windows sources where it composes the
// guardian client; until then only tests read it.
#[cfg_attr(not(test), allow(dead_code))]
pub(in super::super::super) fn availability(
    process_x64: bool,
    host: &dyn HostSource,
    smbios: &dyn SmbiosSource,
) -> Availability {
    let Some(family) = current_host_contract(host) else {
        return Availability {
            reason: UnavailableReason::UnsupportedDevice,
            message: Some(NO_MODEL.into()),
        };
    };
    // Managed reads the metadata under a catch-all: a failed read is
    // unavailable metadata, checked again at the next read.
    let Ok(metadata) = capture_firmware(family, process_x64, host, smbios) else {
        return unvalidated(METADATA_UNAVAILABLE);
    };
    if !metadata.process_x64 || !matches_host(family, &metadata.host) {
        return unvalidated(METADATA_UNAVAILABLE);
    }
    let Some(version) = metadata.reported_ec_version else {
        return unvalidated(METADATA_UNAVAILABLE);
    };
    if Contract::for_firmware(family.model(), version).is_none() {
        // Managed interpolates a two-part `System.Version`.
        return unvalidated(format!(
            "Fan Stop is unavailable: reported EC firmware {}.{} has no reviewed contract for {}.",
            version.0,
            version.1,
            family.model()
        ));
    }
    Availability::AVAILABLE
}

#[cfg(test)]
mod tests {
    use super::*;
    use openblade_domain::fan_stop::admission::{
        SourceError,
        capture::SmbiosUnavailable,
        host::{Architecture, HostKey, PlatformEvidence},
    };
    use std::cell::Cell;

    /// A host that names `product` and reports `ec` in its boot SMBIOS table.
    struct Host {
        manufacturer: &'static str,
        product: &'static str,
        ec: Option<(u8, u8)>,
        registry_fails: bool,
        reads: Cell<usize>,
    }

    fn reviewed() -> &'static Contract {
        &Contract::ALL[0]
    }

    impl Host {
        fn reviewed() -> Self {
            let contract = reviewed();
            let (major, minor) = contract.ec_version();
            Self {
                manufacturer: contract.manufacturer(),
                product: contract.product_name(),
                ec: Some((major as u8, minor as u8)),
                registry_fails: false,
                reads: Cell::new(0),
            }
        }
    }

    impl HostSource for Host {
        fn platform(&self) -> Result<PlatformEvidence, SourceError> {
            Ok(PlatformEvidence {
                is_windows: true,
                is_workstation: true,
                version: (10, 0, 26100, 0),
                architecture: Architecture::X64,
            })
        }

        fn registry(&self, _: HostKey, value: &str) -> Result<Option<String>, SourceError> {
            self.reads.set(self.reads.get() + 1);
            if self.registry_fails {
                return Err(SourceError::win32(5));
            }
            Ok(Some(
                match value {
                    "SystemManufacturer" => self.manufacturer,
                    "SystemProductName" => self.product,
                    _ => "diagnostic",
                }
                .into(),
            ))
        }
    }

    impl SmbiosSource for Host {
        fn raw_table(&self) -> Result<Vec<u8>, SmbiosUnavailable> {
            let (major, minor) = self.ec.ok_or(SmbiosUnavailable { error: Some(87) })?;
            let mut structures = vec![0u8; 0x18];
            structures[1] = 0x18;
            structures[0x16] = major;
            structures[0x17] = minor;
            structures.extend([0, 0, 0x7F, 4, 0, 0, 0, 0]);
            let mut raw = vec![0, 3, 4, 0];
            raw.extend(u32::try_from(structures.len()).unwrap().to_le_bytes());
            raw.extend(structures);
            Ok(raw)
        }
    }

    fn read(host: &Host) -> Availability {
        availability(true, host, host)
    }

    #[test]
    fn a_reviewed_host_on_its_reviewed_firmware_is_available() {
        let host = Host::reviewed();
        assert_eq!(read(&host), Availability::AVAILABLE);
        // Nothing is latched: the next read asks the host again.
        let reads = host.reads.get();
        assert_eq!(read(&host), Availability::AVAILABLE);
        assert!(host.reads.get() > reads);
    }

    #[test]
    fn an_unreviewed_host_is_an_unsupported_device() {
        for host in [
            Host {
                product: "Blade 16 - RZ09-9999",
                ..Host::reviewed()
            },
            Host {
                manufacturer: "Contoso",
                ..Host::reviewed()
            },
            // A registry that cannot be read names no family either.
            Host {
                registry_fails: true,
                ..Host::reviewed()
            },
        ] {
            assert_eq!(
                read(&host),
                Availability {
                    reason: UnavailableReason::UnsupportedDevice,
                    message: Some(NO_MODEL.into()),
                }
            );
        }
    }

    #[test]
    fn unreadable_metadata_is_unavailable_until_the_next_read() {
        // Not an x64 process, and an SMBIOS table that cannot be read.
        let host = Host::reviewed();
        assert_eq!(
            availability(false, &host, &host),
            unvalidated(METADATA_UNAVAILABLE)
        );
        let unread = Host {
            ec: None,
            ..Host::reviewed()
        };
        assert_eq!(read(&unread), unvalidated(METADATA_UNAVAILABLE));
        assert_eq!(read(&Host::reviewed()), Availability::AVAILABLE);
    }

    #[test]
    fn an_unreviewed_ec_version_names_itself_and_the_model() {
        let host = Host {
            ec: Some((9, 7)),
            ..Host::reviewed()
        };
        let model = reviewed().model();
        assert_eq!(
            read(&host),
            unvalidated(format!(
                "Fan Stop is unavailable: reported EC firmware 9.7 has no reviewed contract for {model}."
            ))
        );
        assert!(!read(&host).available());
    }
}
