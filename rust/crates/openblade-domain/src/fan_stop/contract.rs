//! Managed `FanStopModelContract` (`OpenBlade.Protocol/FanStopModelContract.cs`):
//! the reviewed exact-model EC contracts the guardian may drive.
//!
//! Each entry has its own firmware review. Matching logical mailbox indices
//! alone is not enough: the host transport, completion, FE and Auto paths
//! must all implement the same bounded contract before an entry is added.
//! The catalog is closed: a [`Contract`] exists only as one of
//! [`Contract::ALL`], so a journal or a caller can never name a model into
//! existence. Host, HID and firmware admission stay with the host; this is
//! the data they compare against.

use super::journal::ContractEvidence;
use sha2::{Digest, Sha256};
use std::string::String;

/// The Razer USB vendor every contract's control HID uses.
pub const VENDOR_ID: u16 = 0x1532;
/// The system manufacturer every contract's exact host identity names.
pub const MANUFACTURER: &str = "Razer";

/// One reviewed exact-model, exact-firmware direct zero/Auto contract.
#[derive(Debug, Eq, PartialEq)]
pub struct Contract {
    model: &'static str,
    product_id: u16,
    product_name: &'static str,
    firmware_identity: &'static str,
    ec_version: (u16, u16),
    firmware_sha256: &'static str,
    description: &'static str,
    physically_validated: bool,
    board_ssid: Option<u16>,
}

impl Contract {
    /// Managed `FanStopModelContract.All`, in its order.
    pub const ALL: &'static [Contract] = &[
        Contract {
            model: "RZ09-0581",
            product_id: 0x02E0,
            product_name: "Blade 16 - RZ09-0581",
            firmware_identity: "SO6120-EC1.04",
            ec_version: (1, 4),
            firmware_sha256: "8537E9FD55B7B35504D8D87B0191ACC4391B67365B3FE72F6E1029A424C9E707",
            description: "SO6120 EC1.04 RZ09-0581 reviewed direct zero/Auto contract",
            physically_validated: true,
            board_ssid: None,
        },
        // docs/fan-stop-so6110-source-review.md: EC1.09, exact-model updater
        // 300/301 ingress and selector-first Auto handback. SMBIOS reports the
        // EC version; it does not attest the running image hash.
        Contract {
            model: "RZ09-0528",
            product_id: 0x02C6,
            product_name: "Blade 16 - RZ09-0528",
            firmware_identity: "SO6110-EC1.09",
            ec_version: (1, 9),
            firmware_sha256: "44DC4E4C92EA4BE9DEF93670A95B2BF859CB648B8DFE393FB5877735DEBBEF5D",
            description: "SO6110 EC1.09 RZ09-0528 reviewed direct zero/Auto contract",
            physically_validated: false,
            board_ssid: None,
        },
        // Standard and Lamborghini use distinct firmware families. Their
        // read-only mapped E3/E4 board identifiers disambiguate version overlap.
        Contract {
            model: "RZ09-0483",
            product_id: 0x029F,
            product_name: "Blade 16 - RZ09-0483",
            firmware_identity: "SO690-EC2.01",
            ec_version: (2, 1),
            firmware_sha256: "CBEE52C89DB0E9415865867BA053B415E0239BBEC56A41AB25A35013370FCA3C",
            description: "SO690 EC2.01 RZ09-0483 standard SSID3006 reviewed direct zero/Auto contract",
            physically_validated: false,
            board_ssid: Some(0x3006),
        },
        Contract {
            model: "RZ09-0483",
            product_id: 0x029F,
            product_name: "Blade 16 - RZ09-0483",
            firmware_identity: "SO695-LB-EC1.01",
            ec_version: (1, 1),
            firmware_sha256: "486DAAB302359085B421C0C68D8092BE910930A2EF3912EC39DD8F04C89464B8",
            description: "SO695 EC1.01 RZ09-0483 Lamborghini SSID3009 reviewed direct zero/Auto contract",
            physically_validated: false,
            board_ssid: Some(0x3009),
        },
        // docs/fan-stop-so6100-source-review.md: independent two-channel FE,
        // final command-clear and selector-first feedback review.
        Contract {
            model: "RZ09-0510",
            product_id: 0x02B7,
            product_name: "Blade 16 - RZ09-0510",
            firmware_identity: "SO6100-EC1.02",
            ec_version: (1, 2),
            firmware_sha256: "D2BA85D82E76B594C448EAAA578DF0EC2817AF5AF509D548A54A51A3845E4D43",
            description: "SO6100 EC1.02 RZ09-0510 reviewed direct zero/Auto contract",
            physically_validated: false,
            board_ssid: None,
        },
        Contract {
            model: "RZ09-0530",
            product_id: 0x02C5,
            product_name: "Blade 14 - RZ09-0530",
            firmware_identity: "PI4110-EC1.03",
            ec_version: (1, 3),
            firmware_sha256: "AECACCA42102C17F4B2731A2AB28EBD92E154D0D997A708E41E7E36D56FC2224",
            description: "PI4110 EC1.03 RZ09-0530 reviewed direct zero/Auto contract",
            physically_validated: false,
            board_ssid: None,
        },
        Contract {
            model: "RZ09-0421",
            product_id: 0x028A,
            product_name: "Blade 15 (2022) - RZ09-0421",
            firmware_identity: "CH580-EC1.03",
            ec_version: (1, 3),
            firmware_sha256: "F96A009F65C49E89C76BB0874587472BEACE315A6CC616BC8DA1BDE845CB9C1B",
            description: "CH580 EC1.03 RZ09-0421 reviewed direct zero/Auto contract",
            physically_validated: false,
            board_ssid: None,
        },
        Contract {
            model: "RZ09-0427",
            product_id: 0x028C,
            product_name: "Blade 14 (2022) - RZ09-0427",
            firmware_identity: "PI480-EC1.03",
            ec_version: (1, 3),
            firmware_sha256: "312343A3CEBD56FCB97CEFCFC103B17BD481098E4122F2B6680AB46E93FC0B9F",
            description: "PI480 EC1.03 RZ09-0427 reviewed direct zero/Auto contract",
            physically_validated: false,
            board_ssid: None,
        },
        Contract {
            model: "RZ09-0427",
            product_id: 0x028C,
            product_name: "Blade 14 (2022) - RZ09-0427",
            firmware_identity: "PI480-EC1.06",
            ec_version: (1, 6),
            firmware_sha256: "2482E6DED196B6378E92AD857CC07B2F9DB0B9AA392996172D09548F6CF6EF86",
            description: "PI480 EC1.06 RZ09-0427 reviewed direct zero/Auto contract",
            physically_validated: false,
            board_ssid: None,
        },
        // The truncated DMI product name is the exact existing catalog identity.
        Contract {
            model: "RZ09-0330",
            product_id: 0x0253,
            product_name: "Blade 15 Advanced Model (Early 2020) - RZ09-033",
            firmware_identity: "CH551-EC1.01",
            ec_version: (1, 1),
            firmware_sha256: "0487BD1357B6AC6C2C18B8E514B6A1098CB8E198B534E588045770A8C7140689",
            description: "CH551 EC1.01 RZ09-0330 reviewed direct zero/Auto contract",
            physically_validated: false,
            board_ssid: None,
        },
    ];

    /// Managed `ForProfile`: the entries of one exact product profile.
    pub fn for_profile<'a>(
        model: &'a str,
        product_id: u16,
        product_name: &'a str,
    ) -> impl Iterator<Item = &'static Contract> + 'a {
        Self::ALL.iter().filter(move |contract| {
            contract.model == model
                && contract.product_id == product_id
                && contract.product_name == product_name
        })
    }

    /// Managed `ForFirmware`: the one entry for a model's reported EC
    /// version. Managed `SingleOrDefault` throws when several entries match;
    /// this refuses them all and never picks one.
    pub fn for_firmware(model: &str, ec_version: (u16, u16)) -> Option<&'static Contract> {
        let mut matches = Self::ALL
            .iter()
            .filter(|contract| contract.model == model && contract.ec_version == ec_version);
        match (matches.next(), matches.next()) {
            (Some(only), None) => Some(only),
            _ => None,
        }
    }

    pub const fn model(&self) -> &'static str {
        self.model
    }
    /// The exact Windows system manufacturer host admission compares.
    pub const fn manufacturer(&self) -> &'static str {
        MANUFACTURER
    }
    pub const fn vendor_id(&self) -> u16 {
        VENDOR_ID
    }
    pub const fn product_id(&self) -> u16 {
        self.product_id
    }
    /// The exact Windows product name host admission compares.
    pub const fn product_name(&self) -> &'static str {
        self.product_name
    }
    pub const fn firmware_identity(&self) -> &'static str {
        self.firmware_identity
    }
    /// The SMBIOS-reported EC version as (major, minor).
    pub const fn ec_version(&self) -> (u16, u16) {
        self.ec_version
    }
    /// Uppercase hex SHA-256 of the reviewed firmware image.
    pub const fn firmware_sha256(&self) -> &'static str {
        self.firmware_sha256
    }
    pub const fn physically_validated(&self) -> bool {
        self.physically_validated
    }
    /// The read-only E3/E4 board identifier this contract requires before
    /// any duty snapshot is accepted, when its firmware family needs one.
    pub const fn board_ssid(&self) -> Option<u16> {
        self.board_ssid
    }

    /// Managed `ContractSha256`: uppercase hex SHA-256 of the description.
    pub fn contract_sha256(&self) -> String {
        Sha256::digest(self.description.as_bytes())
            .iter()
            .map(|byte| std::format!("{byte:02X}"))
            .collect()
    }

    /// Managed `DeviceIdentity`: `model/VVVV:PPPP`.
    pub fn device_identity(&self) -> String {
        std::format!("{}/{VENDOR_ID:04X}:{:04X}", self.model, self.product_id)
    }

    /// The identities and digests the guardian journal binds.
    pub fn evidence(&self) -> ContractEvidence {
        ContractEvidence {
            device_identity: self.device_identity(),
            firmware_identity: self.firmware_identity.into(),
            contract_sha256: self.contract_sha256(),
            firmware_sha256: self.firmware_sha256.into(),
        }
    }
}
