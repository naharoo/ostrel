use ostrel_config::SdkConfig;
use serde_json::json;

use super::*;

const NEITHER: BuildFeatures = BuildFeatures {
    test_clock: false,
    profiling: false,
};

fn version_of(version: &str) -> SdkVersion {
    version.parse().expect("a release version")
}

#[test]
fn the_report_names_the_binary_the_gateway_protocol_and_the_sdk_bands() {
    let version = version_of("1.9.3");
    let window = SupportWindow::new(version, &SdkConfig::default());

    assert_eq!(
        report("1.9.3", version, &window, NEITHER),
        json!({
            "binary": "1.9.3",
            "gateway_protocols": ["ostrel.gateway.v1"],
            "features": {"test_clock": false, "profiling": false},
            "sdks": {"release": "1.9.3", "oldest_supported": "1.5", "oldest_served": "1.3"},
        })
    );
}

#[test]
fn a_narrower_window_moves_both_bands_up() {
    let version = version_of("1.9.0");
    let window = SupportWindow::new(
        version,
        &SdkConfig {
            supported_minor_window: 1,
        },
    );

    assert_eq!(
        report("1.9.0", version, &window, NEITHER)["sdks"],
        json!({"release": "1.9.0", "oldest_supported": "1.8", "oldest_served": "1.6"})
    );
}

#[test]
fn a_release_younger_than_its_window_is_deep_serves_its_whole_line() {
    let version = version_of("0.1.0");
    let window = SupportWindow::new(version, &SdkConfig::default());

    assert_eq!(
        report("0.1.0", version, &window, NEITHER)["sdks"],
        json!({"release": "0.1.0", "oldest_supported": "0.0", "oldest_served": "0.0"})
    );
}

#[test]
fn the_binary_version_is_a_release_the_sdk_window_can_judge() {
    assert_eq!(binary_release(), BINARY_VERSION.parse().expect("a release"));
}

#[test]
fn each_feature_is_reported_on_its_own() {
    let version = version_of("1.0.0");
    let window = SupportWindow::new(version, &SdkConfig::default());

    let only_test_clock = BuildFeatures {
        test_clock: true,
        profiling: false,
    };
    let only_profiling = BuildFeatures {
        test_clock: false,
        profiling: true,
    };

    assert_eq!(
        report("1.0.0", version, &window, only_test_clock)["features"],
        json!({"test_clock": true, "profiling": false})
    );
    assert_eq!(
        report("1.0.0", version, &window, only_profiling)["features"],
        json!({"test_clock": false, "profiling": true})
    );
}

#[test]
fn a_test_clock_switched_on_in_any_crate_that_owns_one_is_reported() {
    for (switches, reported) in [
        (&[false, false][..], false),
        (&[true, false][..], true),
        (&[false, true][..], true),
        (&[true, true][..], true),
        (&[][..], false),
    ] {
        assert_eq!(
            BuildFeatures::from_switches(switches, false).test_clock,
            reported,
            "switches {switches:?}"
        );
    }
}

#[test]
fn profiling_is_passed_through_from_the_binary_own_feature() {
    assert!(BuildFeatures::from_switches(&[], true).profiling);
    assert!(!BuildFeatures::from_switches(&[], false).profiling);
}

#[test]
fn the_test_clock_switches_are_those_of_core_and_of_the_postgres_and_redis_backends() {
    assert_eq!(
        TEST_CLOCK_SWITCHES,
        [
            ostrel_core::node_clock::COMPILED_WITH_TEST_CLOCK,
            ostrel_backend_postgres::COMPILED_WITH_TEST_CLOCK,
            ostrel_backend_redis::COMPILED_WITH_TEST_CLOCK,
        ]
    );
}

#[test]
fn the_compiled_features_are_those_this_build_switched_on() {
    let compiled = BuildFeatures::compiled();

    assert_eq!(compiled.profiling, cfg!(feature = "profiling"));
    assert_eq!(compiled.test_clock, TEST_CLOCK_SWITCHES.contains(&true));
}
