use tracing::subscriber::with_default;

use super::DeprecationWarnings;

const SDK: &str = "ostrel_sdk::responder::session";

fn counted(log: impl FnOnce()) -> u64 {
    let warnings = DeprecationWarnings::default();
    with_default(warnings.clone(), log);
    warnings.count()
}

#[test]
fn a_warning_that_says_deprecated_is_counted() {
    assert_eq!(
        counted(
            || tracing::warn!(target: SDK, "the node serves this sdk release only as deprecated")
        ),
        1
    );
}

#[test]
fn each_warning_that_says_deprecated_is_counted_once() {
    assert_eq!(
        counted(|| {
            tracing::warn!(target: SDK, "the node serves this sdk release only as deprecated");
            tracing::warn!(target: SDK, "the node serves this sdk release only as deprecated");
        }),
        2
    );
}

#[test]
fn an_error_that_says_deprecated_is_counted() {
    assert_eq!(counted(|| tracing::error!(target: SDK, "deprecated")), 1);
}

#[test]
fn a_warning_that_does_not_say_deprecated_is_not_counted() {
    assert_eq!(
        counted(|| tracing::warn!(target: SDK, "the session could not be re-authenticated")),
        0
    );
}

#[test]
fn an_event_below_warn_that_says_deprecated_is_not_counted() {
    assert_eq!(
        counted(|| {
            tracing::info!(target: SDK, "deprecated");
            tracing::debug!(target: SDK, "deprecated");
        }),
        0
    );
}

#[test]
fn nothing_logged_is_zero() {
    assert_eq!(counted(|| {}), 0);
}

#[test]
fn a_field_other_than_the_message_does_not_count() {
    assert_eq!(
        counted(|| tracing::warn!(target: SDK, reason = "deprecated", "kept")),
        0
    );
}

#[test]
fn a_warning_of_another_crate_that_says_deprecated_is_not_counted() {
    assert_eq!(
        counted(|| tracing::warn!(target: "h2::proto", "a setting is deprecated")),
        0
    );
}

#[test]
fn a_warning_of_the_sdk_is_counted_whatever_its_module() {
    assert_eq!(counted(|| tracing::warn!(target: SDK, "deprecated")), 1);
}

#[test]
fn a_warning_of_the_driver_crate_is_not_counted() {
    assert_eq!(
        counted(|| tracing::warn!(target: "ostrel_sdk_conformance::runner", "deprecated")),
        0
    );
}
