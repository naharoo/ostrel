use serde_json::json;

use super::*;

const US: i64 = 1_000_000;
const NOW: i64 = 1_800_000_000 * US;

#[test]
fn a_time_is_the_utc_instant_to_the_second() {
    assert_eq!(utc(1_800_000_000 * US), "2027-01-15 08:00:00 UTC");
    assert_eq!(utc(1_800_000_016 * US + 999_999), "2027-01-15 08:00:16 UTC");
    assert_eq!(utc(0), "1970-01-01 00:00:00 UTC");
    assert_eq!(utc(1_767_225_600 * US), "2026-01-01 00:00:00 UTC");
}

#[test]
fn a_leap_day_and_the_end_of_a_year_are_dated_right() {
    assert_eq!(utc(1_709_164_800 * US), "2024-02-29 00:00:00 UTC");
    assert_eq!(utc(1_735_689_599 * US), "2024-12-31 23:59:59 UTC");
}

#[test]
fn a_time_before_the_epoch_is_shown_as_the_epoch_and_never_panics() {
    assert_eq!(utc(-5 * US), "1970-01-01 00:00:00 UTC");
}

#[test]
fn a_time_is_told_relative_to_now_in_the_largest_unit_that_fits() {
    let relative = |at: i64| relative_to(NOW, at);

    assert_eq!(relative(NOW - 16 * US), "16 s ago");
    assert_eq!(relative(NOW - 59 * US), "59 s ago");
    assert_eq!(relative(NOW - 60 * US), "1 min ago");
    assert_eq!(relative(NOW - 3 * 60 * US), "3 min ago");
    assert_eq!(relative(NOW - 2 * 3600 * US), "2 h ago");
    assert_eq!(relative(NOW - 3 * 86_400 * US), "3 d ago");
    assert_eq!(relative(NOW + 14 * US), "in 14 s");
    assert_eq!(relative(NOW + 90 * 60 * US), "in 1 h");
    assert_eq!(relative(NOW), "now");
}

#[test]
fn an_id_is_shortened_to_its_prefix_and_its_last_six_characters() {
    assert_eq!(
        short_id("c_0193a7e2-5f1c-7d42-b8e0-6c2f9a14d3b7"),
        "c_…14d3b7"
    );
    assert_eq!(
        short_id("n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e21"),
        "n_…4d5e21"
    );
    assert_eq!(short_id("short"), "short");
    assert_eq!(short_id(""), "");
}

#[test]
fn an_op_is_split_into_its_package_and_its_service_and_method() {
    assert_eq!(
        op_parts("acme.orders.v1.Orders/Create"),
        ("acme.orders.v1.".to_owned(), "Orders/Create".to_owned())
    );
    assert_eq!(op_parts("Create"), (String::new(), "Create".to_owned()));
}

#[test]
fn a_state_is_a_badge_class_and_an_outcome_a_tone() {
    assert_eq!(state_class("RUNNING"), "st-running");
    assert_eq!(state_class("QUEUED"), "st-queued");
    assert_eq!(state_class("BACKOFF"), "st-backoff");
    assert_eq!(state_class("WAITING"), "st-waiting");
    assert_eq!(state_class("COMPLETED"), "st-completed");
    assert_eq!(state_class("ADMITTED"), "st-queued");
    assert_eq!(outcome_tone("OK"), "oc-ok");
    assert_eq!(outcome_tone("CANCELLED"), "oc-neutral");
    assert_eq!(outcome_tone("DEADLINE_EXCEEDED"), "oc-warn");
    assert_eq!(outcome_tone("INTERNAL"), "oc-bad");
}

#[test]
fn a_json_value_is_read_by_the_accessors_and_a_missing_member_is_empty() {
    let view = J::new(
        json!({"op": "a/b", "n": 7, "yes": true, "items": [{"x": 1}, {"x": 2}], "inner": {"k": "v"}, "t": 1_800_000_000_000_000_i64}),
        NOW,
    );

    assert_eq!(view.s("op"), "a/b");
    assert_eq!(view.s("n"), "7");
    assert_eq!(view.s("missing"), "");
    assert_eq!(view.n("n"), 7);
    assert_eq!(view.n("missing"), 0);
    assert!(view.b("yes"));
    assert!(!view.b("missing"));
    assert!(view.has("op") && !view.has("missing"));
    assert_eq!(
        view.list("items")
            .iter()
            .map(|item| item.n("x"))
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(view.list("missing").len(), 0);
    assert_eq!(view.at("inner").s("k"), "v");
    assert_eq!(view.at("missing").s("k"), "");
    assert_eq!(view.time("t"), "2027-01-15 08:00:00 UTC");
    assert_eq!(view.time("missing"), "");
}

#[test]
fn a_state_or_an_outcome_the_ui_does_not_know_is_neutral_not_a_colour_of_a_known_one() {
    assert_eq!(state_class("WARPED"), "st-unknown");
    assert_eq!(outcome_tone("WARPED"), "oc-unknown");
    for state in [
        "ADMITTED",
        "WAITING",
        "QUEUED",
        "RUNNING",
        "BACKOFF",
        "COMPLETED",
    ] {
        assert_ne!(state_class(state), "st-unknown", "{state}");
    }
}

#[test]
fn every_outcome_code_of_the_wire_has_a_tone_of_its_own_kind() {
    use ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode;
    for number in 1..=16 {
        let code = OutcomeCode::try_from(number).unwrap();
        assert_ne!(outcome_tone(code.as_str_name()), "oc-unknown", "{code:?}");
    }
    assert_eq!(outcome_tone("OK"), "oc-ok");
    assert_eq!(outcome_tone("NO_RESPONDERS"), "oc-bad");
    assert_eq!(outcome_tone("CANCELLED"), "oc-neutral");
    assert_eq!(outcome_tone("APP_ERROR"), "oc-warn");
}

#[test]
fn a_span_is_told_in_milliseconds_seconds_or_minutes() {
    assert_eq!(span_text(250_000), "250 ms");
    assert_eq!(span_text(5_000_000), "5 s");
    assert_eq!(span_text(60_000_000), "1 min");
    assert_eq!(span_text(125_000_000), "2 min 5 s");
}

#[test]
fn a_trace_id_is_shortened_to_its_ends() {
    assert_eq!(
        short_id_middle("0af7651916cd43dd8448eb211c80319c"),
        "0af765…319c"
    );
    assert_eq!(short_id_middle("abc"), "abc");
}
