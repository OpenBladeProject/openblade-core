//! What one package version carries. The header of package.bin selects it, and
//! the readers take the image list, the recipe name, the epoch record's
//! version and the inventory layout from here, so a package never gains or
//! loses a role on the way. The managed readers and writers state the same
//! table in NativePackageRecipe.cs, and native-package-v3.json holds both to
//! it.

/// Whether a package may carry the Fan Stop guardian. The stage that admits
/// Fan Stop opens this together with the managed
/// `NativePackageRecipe.GuardianAdmitted`. Until then a package or an epoch
/// that names a guardian is refused as a whole, before any of its images is
/// used.
pub(super) const GUARDIAN_ADMITTED: bool = false;

pub(super) const GUARDIAN: &str = "guardian";
const PACKAGE_V3: &str = "OpenBlade.NativePackage.v3";
const EPOCH_V2: &str = "OpenBlade.NativeEpoch.v2";

/// One role image: its file in an epoch's app folder, its artifact role, and
/// the package record field that holds its artifact record.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct RoleImage {
    pub(super) file: &'static str,
    pub(super) role: &'static str,
    pub(super) record_field: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Recipe {
    pub(super) name: &'static str,
    pub(super) package_header: &'static str,
    pub(super) package_fields: usize,
    pub(super) epoch_header: &'static str,
    pub(super) epoch_fields: usize,
    /// The start of roles.bin, which ends in one digest for each image.
    pub(super) inventory_header: &'static [u8],
    pub(super) images: &'static [RoleImage],
}

const SERVICE: RoleImage = RoleImage {
    file: "OpenBlade.Service.exe",
    role: "service",
    record_field: 8,
};
const AGENT: RoleImage = RoleImage {
    file: "OpenBlade.SessionAgent.exe",
    role: "agent",
    record_field: 9,
};

static SERVICE_AND_AGENT: Recipe = Recipe {
    name: "two-executables-static-crt-system-imports-v2",
    package_header: "OpenBlade.NativePackage.v2",
    package_fields: 12,
    epoch_header: "OpenBlade.NativeEpoch.v1",
    epoch_fields: 11,
    inventory_header: b"OpenBlade.WindowsNativeRoles\0v1\0win-x64\0",
    images: &[SERVICE, AGENT],
};

static WITH_GUARDIAN: Recipe = Recipe {
    name: "three-executables-static-crt-system-imports-v3",
    package_header: PACKAGE_V3,
    package_fields: 13,
    epoch_header: EPOCH_V2,
    epoch_fields: 12,
    inventory_header: b"OpenBlade.WindowsNativeRoles\0v2\0win-x64\0",
    images: &[
        SERVICE,
        AGENT,
        // After every field of the two-role record, so those keep their positions.
        RoleImage {
            file: "OpenBlade.FanStop.Guardian.exe",
            role: GUARDIAN,
            record_field: 12,
        },
    ],
};

impl Recipe {
    pub(super) fn with_guardian(guardian: bool) -> &'static Self {
        if guardian {
            &WITH_GUARDIAN
        } else {
            &SERVICE_AND_AGENT
        }
    }
    pub(super) fn has_guardian(&self) -> bool {
        self.images.iter().any(|image| image.role == GUARDIAN)
    }
    /// The recipe a package record's header selects, or nothing while
    /// `admitted` keeps the guardian's closed. Production passes
    /// [`GUARDIAN_ADMITTED`].
    pub(super) fn of_package(record: &[u8], admitted: bool) -> Option<&'static Self> {
        Self::selected(record, PACKAGE_V3, admitted)
    }
    /// The same for an epoch record.
    pub(super) fn of_epoch(record: &[u8], admitted: bool) -> Option<&'static Self> {
        Self::selected(record, EPOCH_V2, admitted)
    }
    fn selected(record: &[u8], header: &str, admitted: bool) -> Option<&'static Self> {
        let guardian = record
            .strip_prefix(header.as_bytes())
            .is_some_and(|rest| rest.starts_with(b"\n"));
        (admitted || !guardian).then(|| Self::with_guardian(guardian))
    }
}
