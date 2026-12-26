//! What `ostrel version` reports: this binary, the Gateway protocol it serves, and the SDKs it accepts.

use ostrel_core::sdk_support::{SdkSupport, SdkVersion, SupportWindow};
use ostrel_gateway_proto::ostrel::gateway::v1::gateway_server::SERVICE_NAME;
use serde_json::{Value, json};

/// The name the probe of [`oldest_minor`] gives the SDK it asks about; the window reads the version only.
const PROBED_SDK: &str = "ostrel";

/// This binary's own version, which is the release every SDK is judged against.
pub const BINARY_VERSION: &str = env!("CARGO_PKG_VERSION");

/// This binary's version as the support window reads it.
#[expect(
    clippy::expect_used,
    reason = "the version is this workspace's own, and a test of this module parses it"
)]
pub fn binary_release() -> SdkVersion {
    BINARY_VERSION
        .parse()
        .expect("the binary's own version is a release")
}

/// The version of the Gateway protocol, which is the protobuf package its service is declared in.
pub fn gateway_protocol() -> &'static str {
    SERVICE_NAME
        .rsplit_once('.')
        .map_or(SERVICE_NAME, |(package, _service)| package)
}

/// The oldest minor of the release's own line whose SDKs the window still treats as one of `accepted`,
/// asked of the window minor by minor rather than restated from how it draws its bands.
fn oldest_minor(window: &SupportWindow, release: SdkVersion, accepted: &[SdkSupport]) -> u32 {
    (0..=release.minor)
        .find(|minor| {
            let probed = format!("{PROBED_SDK}/{}.{minor}.0", release.major);
            accepted.contains(&window.support(Some(&probed)))
        })
        .unwrap_or(release.minor)
}

fn line(major: u32, minor: u32) -> String {
    format!("{major}.{minor}")
}

/// The cargo features that change what a binary is, as this build has them: a shipped binary has both off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuildFeatures {
    pub test_clock: bool,
    pub profiling: bool,
}

/// The `test-clock` switch of each crate that owns one, as this build has it; one on makes the binary a test binary.
const TEST_CLOCK_SWITCHES: &[bool] = &[
    ostrel_core::node_clock::COMPILED_WITH_TEST_CLOCK,
    ostrel_backend_postgres::COMPILED_WITH_TEST_CLOCK,
    ostrel_backend_redis::COMPILED_WITH_TEST_CLOCK,
];

impl BuildFeatures {
    /// The features of the binary being run, read from the crates whose code each one changes.
    pub fn compiled() -> Self {
        Self::from_switches(TEST_CLOCK_SWITCHES, cfg!(feature = "profiling"))
    }

    fn from_switches(test_clock_switches: &[bool], profiling: bool) -> Self {
        Self {
            test_clock: test_clock_switches.contains(&true),
            profiling,
        }
    }
}

pub fn report(
    binary: &str,
    release: SdkVersion,
    sdks: &SupportWindow,
    features: BuildFeatures,
) -> Value {
    let supported = oldest_minor(sdks, release, &[SdkSupport::Supported]);
    let served = oldest_minor(
        sdks,
        release,
        &[SdkSupport::Supported, SdkSupport::Deprecated],
    );
    json!({
        "binary": binary,
        "gateway_protocols": [gateway_protocol()],
        "features": {
            "test_clock": features.test_clock,
            "profiling": features.profiling,
        },
        "sdks": {
            "release": release.to_string(),
            "oldest_supported": line(release.major, supported),
            "oldest_served": line(release.major, served),
        },
    })
}

#[cfg(test)]
#[path = "version_test.rs"]
mod version_test;
