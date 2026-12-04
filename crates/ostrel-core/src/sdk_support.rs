//! Which SDKs a release of Ostrel serves, which every listener asks of every RPC.

use std::fmt;
use std::str::FromStr;

use ostrel_config::SdkConfig;

use crate::admission::rejection::Rejection;

/// How many minors below the supported window a release still serves. No config key sets it, and with the
/// default window it is what makes the oldest served minor the one the support window names.
const DEPRECATED_MINORS: u32 = 2;

/// A version of the one semver line the Ostrel binary and every SDK share.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SdkVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

/// The SDK an RPC comes from, as its `ostrel-sdk` metadata names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sdk {
    pub name: String,
    pub version: SdkVersion,
}

/// Why an `ostrel-sdk` metadata value names no SDK this node can read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SdkError {
    #[error("an sdk is named `<name>/<version>`")]
    NotNameAndVersion,
    #[error("an sdk name is empty")]
    EmptyName,
    #[error("an sdk version is `<major>.<minor>.<patch>`")]
    NotSemver,
}

/// How a release treats the SDK of an RPC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SdkSupport {
    /// Within the release's window.
    Supported,
    /// Below the window and still served: a responder is told so in its `Welcome`, and the node reports it.
    Deprecated,
    /// Older than this release serves: no RPC of it runs.
    Unsupported,
    /// The RPC names no SDK, or names one this node cannot read, so the window cannot be applied to it.
    Unknown,
}

/// The SDKs one release of Ostrel serves: the minors of its own line it supports, and the older ones it
/// still serves while reporting them.
#[derive(Debug, Clone)]
pub struct SupportWindow {
    release: SdkVersion,
    supported_minors: u32,
    deprecated_minors: u32,
}

impl SupportWindow {
    pub fn new(release: SdkVersion, sdk: &SdkConfig) -> Self {
        Self {
            release,
            supported_minors: sdk.supported_minor_window,
            deprecated_minors: sdk.supported_minor_window + DEPRECATED_MINORS,
        }
    }

    /// How this release treats the SDK the RPC's metadata names.
    ///
    /// Only the minors of the release's own line are within a window: an SDK of an older line is older than
    /// every minor of this one, and a newer line is one this release cannot judge and the Gateway protocol's
    /// own version governs.
    pub fn support(&self, identification: Option<&str>) -> SdkSupport {
        let Some(sdk) = identification.and_then(|named| named.parse::<Sdk>().ok()) else {
            return SdkSupport::Unknown;
        };
        if sdk.version.major != self.release.major {
            return if sdk.version.major > self.release.major {
                SdkSupport::Supported
            } else {
                SdkSupport::Unsupported
            };
        }
        if sdk.version.minor >= self.oldest(self.supported_minors) {
            SdkSupport::Supported
        } else if sdk.version.minor >= self.oldest(self.deprecated_minors) {
            SdkSupport::Deprecated
        } else {
            SdkSupport::Unsupported
        }
    }

    /// How this release treats the SDK of the RPC, refusing one it no longer serves. Every listener asks
    /// this of every RPC, so a deprecated or unreadable SDK is reported in one place.
    pub fn admitted(&self, identification: Option<&str>) -> Result<SdkSupport, Rejection> {
        let support = self.support(identification);
        let named = identification.unwrap_or_default();
        match support {
            SdkSupport::Supported => {}
            SdkSupport::Deprecated => {
                tracing::info!(sdk = %named, "an rpc comes from a deprecated sdk");
            }
            SdkSupport::Unknown => {
                tracing::debug!(sdk = %named, "an rpc names no sdk this node can read");
            }
            SdkSupport::Unsupported => {
                tracing::warn!(sdk = %named, "an rpc comes from an sdk this release no longer serves");
                return Err(Rejection::SdkUnsupported);
            }
        }
        Ok(support)
    }

    /// The oldest minor of the release's line that is still within `minors` of it; the first minor of the
    /// line for a release younger than the window is deep.
    fn oldest(&self, minors: u32) -> u32 {
        self.release.minor.saturating_sub(minors)
    }
}

impl FromStr for Sdk {
    type Err = SdkError;

    fn from_str(identification: &str) -> Result<Self, Self::Err> {
        let (name, version) = identification
            .split_once('/')
            .ok_or(SdkError::NotNameAndVersion)?;
        if name.is_empty() {
            return Err(SdkError::EmptyName);
        }
        Ok(Self {
            name: name.to_owned(),
            version: version.parse()?,
        })
    }
}

impl FromStr for SdkVersion {
    type Err = SdkError;

    /// Reads the version a release or an SDK carries. A pre-release or build suffix is kept out of the
    /// comparison: a release candidate of a version is that version's.
    fn from_str(version: &str) -> Result<Self, Self::Err> {
        let core = version
            .split_once(['-', '+'])
            .map_or(version, |(core, _suffix)| core);
        let mut numbers = core.split('.');
        let mut number = || {
            numbers
                .next()
                .and_then(|number| number.parse().ok())
                .ok_or(SdkError::NotSemver)
        };
        let version = Self {
            major: number()?,
            minor: number()?,
            patch: number()?,
        };
        if numbers.next().is_some() {
            return Err(SdkError::NotSemver);
        }
        Ok(version)
    }
}

impl fmt::Display for SdkVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl fmt::Display for Sdk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.name, self.version)
    }
}

#[cfg(test)]
#[path = "sdk_support_test.rs"]
mod sdk_support_test;
