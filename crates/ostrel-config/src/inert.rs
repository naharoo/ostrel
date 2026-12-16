//! The config a node accepts and does nothing with in this release.

use crate::{
    ClusterConfig, ControlSessionConfig, DekCacheConfig, DekRotationConfig, McpConfig, UiConfig,
};

/// A section of the config that the schema accepts and no code reads yet, which a node says so at start when
/// the operator's file sets it.
pub(crate) struct InertSection {
    /// The section as the file writes it.
    pub(crate) path: &'static str,
    /// The Rust field a reader of the section goes through, `parent.field`, which a test searches the code
    /// for: a section with a reader no longer belongs here.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "only the test that checks the list against the sources reads it"
        )
    )]
    pub(crate) read_as: &'static str,
    set_in: fn(&ClusterConfig) -> bool,
}

/// Every inert section, in the order a file lists them. A section leaves the list in the change that builds
/// what reads it.
pub(crate) const INERT_SECTIONS: [InertSection; 9] = [
    InertSection {
        path: "control.public_url",
        read_as: "control.public_url",
        set_in: |config| config.control.public_url.is_some(),
    },
    InertSection {
        path: "control.ui",
        read_as: "control.ui",
        set_in: |config| config.control.ui != UiConfig::default(),
    },
    InertSection {
        path: "control.mcp",
        read_as: "control.mcp",
        set_in: |config| config.control.mcp != McpConfig::default(),
    },
    InertSection {
        path: "control.session",
        read_as: "control.session",
        set_in: |config| config.control.session != ControlSessionConfig::default(),
    },
    InertSection {
        path: "auth.control.ui",
        read_as: "control.ui",
        set_in: |config| {
            config
                .auth
                .control
                .as_ref()
                .is_some_and(|control| control.ui.is_some())
        },
    },
    InertSection {
        path: "crypto.payload_encryption.static",
        read_as: "payload_encryption.static_keys",
        set_in: |config| config.crypto.payload_encryption.static_keys.is_some(),
    },
    InertSection {
        path: "crypto.payload_encryption.aws_kms",
        read_as: "payload_encryption.aws_kms",
        set_in: |config| config.crypto.payload_encryption.aws_kms.is_some(),
    },
    InertSection {
        path: "crypto.payload_encryption.dek_rotation",
        read_as: "payload_encryption.dek_rotation",
        set_in: |config| {
            config.crypto.payload_encryption.dek_rotation != DekRotationConfig::default()
        },
    },
    InertSection {
        path: "crypto.payload_encryption.dek_cache",
        read_as: "payload_encryption.dek_cache",
        set_in: |config| config.crypto.payload_encryption.dek_cache != DekCacheConfig::default(),
    },
];

/// The inert sections `config` sets, in the order of the list. A section is set when it differs from what a file
/// without it gets, so a file that writes a section's defaults out sets nothing.
pub fn inert_sections_set(config: &ClusterConfig) -> Vec<&'static str> {
    INERT_SECTIONS
        .iter()
        .filter(|section| (section.set_in)(config))
        .map(|section| section.path)
        .collect()
}

#[cfg(test)]
#[path = "inert_test.rs"]
mod inert_test;
