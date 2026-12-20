//! The support window as the matrix presents it: the version a participant announces, and the release a node
//! must serve for the window to treat that version each way.
//!
//! The window is a relation between two versions, and the release is the only one of them a test can move: an
//! SDK announces the version it was built at and has no way to announce another, which is what ADR 1043
//! decides and why the cases below are releases rather than builds.

use std::fmt;

use ostrel_config::SdkConfig;
use ostrel_core::admission::rejection::Rejection;
use ostrel_core::sdk_support::{SdkError, SdkSupport, SdkVersion, SupportWindow};

/// How many minors below its window a release still serves. `ostrel-core` keeps the same number as a constant
/// of its own, which no configuration key sets; `window_test` proves that the two agree by asking the window
/// itself what it makes of every release this module derives.
const DEPRECATED_BAND: u32 = 2;

/// The version a participant's SDK announces. Every SDK of the matrix is published at the version of the
/// workspace, so a participant of any language announces the version of the build under test, and one that
/// announced another version fails its cell by the outcome its case expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp(SdkVersion);

impl Stamp {
    /// The version the SDK of this build announces.
    pub fn of_the_build() -> Result<Self, SdkError> {
        ostrel_sdk::SDK_VERSION.parse().map(Self)
    }

    pub fn version(self) -> SdkVersion {
        self.0
    }
}

impl fmt::Display for Stamp {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

/// How a release treats the stamp of a participant. Each case is a release a node serves, derived from the
/// stamp and from the configured window, so that a change to either moves every case with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowCase {
    /// A release of the stamp itself, which serves it.
    Inside,
    /// A release whose window the stamp has fallen out of, which serves it and says so.
    Deprecated,
    /// A release that no longer serves the stamp's minor.
    BelowTheWindow,
    /// A release of a later line, to which the stamp's whole line is older.
    OfAnEarlierLine,
}

impl WindowCase {
    pub const ALL: [Self; 4] = [
        Self::Inside,
        Self::Deprecated,
        Self::BelowTheWindow,
        Self::OfAnEarlierLine,
    ];

    /// The word that names the case in a test name and in a verdict.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Inside => "inside the window",
            Self::Deprecated => "deprecated",
            Self::BelowTheWindow => "below the window",
            Self::OfAnEarlierLine => "of an earlier line",
        }
    }

    /// The release a node must serve for the window to treat `stamp` as this case names.
    pub fn release_served(self, stamp: Stamp) -> SdkVersion {
        let stamped = stamp.version();
        let minors_past = |minors: u32| SdkVersion {
            major: stamped.major,
            minor: stamped.minor.saturating_add(minors).saturating_add(1),
            patch: 0,
        };
        match self {
            Self::Inside => stamped,
            Self::Deprecated => minors_past(supported_minors()),
            Self::BelowTheWindow => minors_past(supported_minors() + DEPRECATED_BAND),
            Self::OfAnEarlierLine => SdkVersion {
                major: stamped.major.saturating_add(1),
                minor: 0,
                patch: 0,
            },
        }
    }

    /// What the window of [`WindowCase::release_served`] says about the stamp.
    pub fn support(self) -> SdkSupport {
        match self {
            Self::Inside => SdkSupport::Supported,
            Self::Deprecated => SdkSupport::Deprecated,
            Self::BelowTheWindow | Self::OfAnEarlierLine => SdkSupport::Unsupported,
        }
    }

    /// Whether a release of this case runs the calls of the stamp at all.
    pub fn serves(self) -> bool {
        match self.support() {
            SdkSupport::Supported | SdkSupport::Deprecated => true,
            SdkSupport::Unsupported | SdkSupport::Unknown => false,
        }
    }
}

impl fmt::Display for WindowCase {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.slug())
    }
}

/// The window a release built as the nodes of the matrix build theirs: the configured one, which no scenario
/// of the matrix changes.
pub fn window_of(release: SdkVersion) -> SupportWindow {
    SupportWindow::new(release, &SdkConfig::default())
}

/// The message a node gives an RPC whose SDK it no longer serves, which every refused fixture prints.
pub fn refusal() -> String {
    Rejection::SdkUnsupported.to_string()
}

fn supported_minors() -> u32 {
    SdkConfig::default().supported_minor_window
}

#[cfg(test)]
#[path = "window_test.rs"]
mod window_test;
