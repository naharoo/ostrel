use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, OutcomeCode, RejectReason};

use super::*;
use crate::admission::rejection::AdmissionError;

/// A release whose minor leaves room for every band of the window below it.
fn release() -> SdkVersion {
    "1.9.0".parse().expect("a version")
}

fn window() -> SupportWindow {
    SupportWindow::new(release(), &SdkConfig::default())
}

fn java(version: &str) -> String {
    format!("ostrel-java/{version}")
}

#[test]
fn the_sdk_of_the_release_itself_is_supported() {
    assert_eq!(
        window().support(Some(&java("1.9.0"))),
        SdkSupport::Supported
    );
}

#[test]
fn the_oldest_minor_of_the_window_is_supported_and_the_next_one_down_is_deprecated() {
    let window = window();

    assert_eq!(window.support(Some(&java("1.5.0"))), SdkSupport::Supported);
    assert_eq!(window.support(Some(&java("1.4.0"))), SdkSupport::Deprecated);
}

#[test]
fn the_oldest_deprecated_minor_is_served_and_the_next_one_down_is_not() {
    let window = window();

    assert_eq!(window.support(Some(&java("1.3.0"))), SdkSupport::Deprecated);
    assert_eq!(
        window.support(Some(&java("1.2.0"))),
        SdkSupport::Unsupported
    );
}

#[test]
fn an_sdk_newer_than_the_release_is_supported() {
    let window = window();

    assert_eq!(window.support(Some(&java("1.10.0"))), SdkSupport::Supported);
    assert_eq!(window.support(Some(&java("2.0.0"))), SdkSupport::Supported);
}

#[test]
fn an_sdk_of_an_older_release_line_is_not_served() {
    assert_eq!(
        SupportWindow::new("2.0.0".parse().expect("a version"), &SdkConfig::default())
            .support(Some(&java("1.9.0"))),
        SdkSupport::Unsupported
    );
}

#[test]
fn the_window_follows_the_configured_count_of_supported_minors() {
    let narrow = SupportWindow::new(
        release(),
        &SdkConfig {
            supported_minor_window: 1,
        },
    );

    assert_eq!(narrow.support(Some(&java("1.8.0"))), SdkSupport::Supported);
    assert_eq!(narrow.support(Some(&java("1.7.0"))), SdkSupport::Deprecated);
    assert_eq!(narrow.support(Some(&java("1.6.0"))), SdkSupport::Deprecated);
    assert_eq!(
        narrow.support(Some(&java("1.5.0"))),
        SdkSupport::Unsupported
    );
}

#[test]
fn a_release_whose_window_reaches_below_its_first_minor_serves_every_minor_of_its_line() {
    let young = SupportWindow::new("0.1.0".parse().expect("a version"), &SdkConfig::default());

    assert_eq!(young.support(Some(&java("0.0.1"))), SdkSupport::Supported);
    assert_eq!(young.support(Some(&java("0.1.0"))), SdkSupport::Supported);
}

#[test]
fn an_rpc_that_names_no_sdk_has_an_unknown_one() {
    assert_eq!(window().support(None), SdkSupport::Unknown);
}

#[test]
fn an_sdk_this_node_cannot_read_is_unknown() {
    let unreadable = [
        "",
        "ostrel-java",
        "/1.9.0",
        "ostrel-java/",
        "ostrel-java/1",
        "ostrel-java/1.9",
        "ostrel-java/1.9.0.1",
        "ostrel-java/one.nine.zero",
        "ostrel-java/-1.9.0",
        "ostrel-java/4294967296.0.0",
    ];

    for identification in unreadable {
        assert_eq!(
            window().support(Some(identification)),
            SdkSupport::Unknown,
            "{identification:?} names no sdk this node can read"
        );
    }
}

#[test]
fn a_prerelease_sdk_is_read_by_the_version_it_builds_on() {
    let window = window();

    assert_eq!(
        window.support(Some(&java("1.9.0-rc.1"))),
        SdkSupport::Supported
    );
    assert_eq!(
        window.support(Some(&java("1.4.0-rc.1+build.7"))),
        SdkSupport::Deprecated
    );
}

#[test]
fn an_sdk_identification_is_read_as_its_name_and_version() {
    let sdk: Sdk = "ostrel-java/1.4.2".parse().expect("an sdk");

    assert_eq!(sdk.name, "ostrel-java");
    assert_eq!(
        sdk.version,
        SdkVersion {
            major: 1,
            minor: 4,
            patch: 2
        }
    );
    assert_eq!(sdk.to_string(), "ostrel-java/1.4.2");
}

#[test]
fn every_way_an_sdk_identification_can_be_malformed_is_named() {
    assert_eq!(
        "ostrel-java".parse::<Sdk>(),
        Err(SdkError::NotNameAndVersion)
    );
    assert_eq!("/1.4.2".parse::<Sdk>(), Err(SdkError::EmptyName));
    assert_eq!("ostrel-java/1.4".parse::<Sdk>(), Err(SdkError::NotSemver));
    assert_eq!(
        SdkError::NotNameAndVersion.to_string(),
        "an sdk is named `<name>/<version>`"
    );
    assert_eq!(SdkError::EmptyName.to_string(), "an sdk name is empty");
    assert_eq!(
        SdkError::NotSemver.to_string(),
        "an sdk version is `<major>.<minor>.<patch>`"
    );
}

#[test]
fn an_rpc_of_a_supported_sdk_runs() {
    assert_eq!(
        window().admitted(Some(&java("1.9.0"))),
        Ok(SdkSupport::Supported)
    );
}

#[test]
fn an_rpc_of_a_deprecated_sdk_runs_and_stays_distinguishable() {
    assert_eq!(
        window().admitted(Some(&java("1.4.0"))),
        Ok(SdkSupport::Deprecated)
    );
}

#[test]
fn an_rpc_that_names_no_sdk_runs() {
    assert_eq!(window().admitted(None), Ok(SdkSupport::Unknown));
}

#[test]
fn an_rpc_of_an_sdk_this_release_no_longer_serves_is_rejected() {
    let refused = window()
        .admitted(Some(&java("1.2.0")))
        .expect_err("an sdk below the window is refused");

    assert_eq!(refused, Rejection::SdkUnsupported);
    assert_eq!(refused.reason(), RejectReason::SdkUnsupported);
    assert_eq!(
        refused.detail(),
        "the sdk of this request is older than this release of Ostrel serves"
    );
    assert_eq!(
        AdmissionError::Rejected(refused).outcome().code(),
        OutcomeCode::Rejected
    );
    assert_eq!(
        AdmissionError::Rejected(Rejection::SdkUnsupported)
            .outcome()
            .executed(),
        Executed::No
    );
}
