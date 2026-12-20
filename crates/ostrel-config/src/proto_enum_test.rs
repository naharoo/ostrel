use ostrel_gateway_proto::ostrel::{self as proto, collect, group_selection};
use serde::Deserialize;

use crate::Location;
use crate::yaml::from_yaml_str;

#[derive(Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Enums {
    #[serde(deserialize_with = "crate::parsed::optional")]
    dispatch: Option<proto::Dispatch>,
    #[serde(deserialize_with = "crate::parsed::optional")]
    delivery: Option<proto::Delivery>,
    #[serde(deserialize_with = "crate::parsed::optional")]
    jitter: Option<proto::Jitter>,
    #[serde(deserialize_with = "crate::parsed::list")]
    retry_on: Vec<proto::RetryOn>,
    #[serde(deserialize_with = "crate::parsed::optional")]
    mode: Option<group_selection::Mode>,
    #[serde(deserialize_with = "crate::parsed::optional")]
    policy: Option<collect::Policy>,
    #[serde(deserialize_with = "crate::parsed::optional")]
    json_unknown_fields: Option<proto::JsonUnknownFields>,
}

fn read(yaml: &str) -> Enums {
    from_yaml_str(yaml).unwrap_or_else(|error| panic!("`{yaml}` must parse: {error}"))
}

fn rejection(yaml: &str) -> crate::ParseError {
    from_yaml_str::<Enums>(yaml).expect_err("enum value must be rejected")
}

#[test]
fn absent_enum_fields_are_unset() {
    assert_eq!(read("{}"), Enums::default());
}

#[test]
fn null_enum_fields_are_unset() {
    assert_eq!(
        read(
            "dispatch: ~\ndelivery: null\njitter: ~\nmode: ~\npolicy: ~\njson_unknown_fields: ~\n"
        ),
        Enums::default()
    );
}

#[test]
fn every_dispatch_value_is_read_by_its_proto_name() {
    assert_eq!(
        read("dispatch: UNICAST\n").dispatch,
        Some(proto::Dispatch::Unicast)
    );
    assert_eq!(
        read("dispatch: BROADCAST\n").dispatch,
        Some(proto::Dispatch::Broadcast)
    );
}

#[test]
fn every_delivery_value_is_read_by_its_proto_name() {
    assert_eq!(
        read("delivery: AT_MOST_ONCE\n").delivery,
        Some(proto::Delivery::AtMostOnce)
    );
    assert_eq!(
        read("delivery: AT_LEAST_ONCE\n").delivery,
        Some(proto::Delivery::AtLeastOnce)
    );
}

#[test]
fn every_jitter_value_is_read_by_its_proto_name() {
    assert_eq!(read("jitter: NONE\n").jitter, Some(proto::Jitter::None));
    assert_eq!(read("jitter: FULL\n").jitter, Some(proto::Jitter::Full));
    assert_eq!(read("jitter: EQUAL\n").jitter, Some(proto::Jitter::Equal));
}

#[test]
fn every_retry_on_value_is_read_by_its_proto_name_in_order() {
    let enums = read(
        "retry_on: [ATTEMPT_TIMEOUT, NO_RESPONDERS, THROTTLED, OVERLOADED, APP_ERROR_RETRYABLE, UNAVAILABLE, RESPONDER_LOST, RESPONDER_FAILED]\n",
    );

    assert_eq!(
        enums.retry_on,
        [
            proto::RetryOn::AttemptTimeout,
            proto::RetryOn::NoResponders,
            proto::RetryOn::Throttled,
            proto::RetryOn::Overloaded,
            proto::RetryOn::AppErrorRetryable,
            proto::RetryOn::Unavailable,
            proto::RetryOn::ResponderLost,
            proto::RetryOn::ResponderFailed,
        ]
    );
}

#[test]
fn every_group_selection_mode_is_read_by_its_proto_name() {
    assert_eq!(read("mode: ANY\n").mode, Some(group_selection::Mode::Any));
    assert_eq!(
        read("mode: PREFERRED\n").mode,
        Some(group_selection::Mode::Preferred)
    );
    assert_eq!(
        read("mode: TARGETED\n").mode,
        Some(group_selection::Mode::Targeted)
    );
}

#[test]
fn every_collect_policy_is_read_by_its_proto_name() {
    assert_eq!(read("policy: ALL\n").policy, Some(collect::Policy::All));
    assert_eq!(
        read("policy: FIRST_OK\n").policy,
        Some(collect::Policy::FirstOk)
    );
    assert_eq!(
        read("policy: QUORUM\n").policy,
        Some(collect::Policy::Quorum)
    );
}

#[test]
fn every_json_unknown_fields_value_is_read_by_its_proto_name() {
    assert_eq!(
        read("json_unknown_fields: REJECT\n").json_unknown_fields,
        Some(proto::JsonUnknownFields::Reject)
    );
    assert_eq!(
        read("json_unknown_fields: IGNORE\n").json_unknown_fields,
        Some(proto::JsonUnknownFields::Ignore)
    );
}

#[test]
fn unspecified_values_are_rejected_listing_the_accepted_names() {
    for (yaml, expected) in [
        (
            "dispatch: DISPATCH_UNSPECIFIED\n",
            "invalid value: string \"DISPATCH_UNSPECIFIED\", expected one of `UNICAST`, `BROADCAST`",
        ),
        (
            "delivery: DELIVERY_UNSPECIFIED\n",
            "invalid value: string \"DELIVERY_UNSPECIFIED\", expected one of `AT_MOST_ONCE`, `AT_LEAST_ONCE`",
        ),
        (
            "jitter: JITTER_UNSPECIFIED\n",
            "invalid value: string \"JITTER_UNSPECIFIED\", expected one of `NONE`, `FULL`, `EQUAL`",
        ),
        (
            "mode: MODE_UNSPECIFIED\n",
            "invalid value: string \"MODE_UNSPECIFIED\", expected one of `ANY`, `PREFERRED`, `TARGETED`",
        ),
        (
            "policy: POLICY_UNSPECIFIED\n",
            "invalid value: string \"POLICY_UNSPECIFIED\", expected one of `ALL`, `FIRST_OK`, `QUORUM`",
        ),
        (
            "json_unknown_fields: JSON_UNKNOWN_FIELDS_UNSPECIFIED\n",
            "invalid value: string \"JSON_UNKNOWN_FIELDS_UNSPECIFIED\", expected one of `REJECT`, `IGNORE`",
        ),
    ] {
        let error = rejection(yaml);
        assert_eq!(error.message(), expected, "{yaml}");
        assert_eq!(
            error.location(),
            Some(Location { line: 1, column: 1 }),
            "{yaml}"
        );
    }
}

#[test]
fn unspecified_retry_on_entry_is_rejected_at_its_entry() {
    let error = rejection("retry_on:\n  - OVERLOADED\n  - RETRY_ON_UNSPECIFIED\n");

    assert_eq!(
        error.message(),
        "invalid value: string \"RETRY_ON_UNSPECIFIED\", expected one of `NO_RESPONDERS`, `THROTTLED`, `OVERLOADED`, `APP_ERROR_RETRYABLE`, `UNAVAILABLE`, `RESPONDER_LOST`, `RESPONDER_FAILED`, `ATTEMPT_TIMEOUT`"
    );
    assert_eq!(error.location(), Some(Location { line: 3, column: 5 }));
}

#[test]
fn lowercase_name_is_rejected() {
    let error = rejection("delivery: at_most_once\n");

    assert_eq!(
        error.message(),
        "invalid value: string \"at_most_once\", expected one of `AT_MOST_ONCE`, `AT_LEAST_ONCE`"
    );
}

#[test]
fn enum_number_is_rejected() {
    let error = rejection("dispatch: 1\n");

    assert_eq!(
        error.message(),
        "invalid value: string \"1\", expected one of `UNICAST`, `BROADCAST`"
    );
}

#[test]
fn enum_must_be_a_string_scalar() {
    let error = rejection("dispatch: [UNICAST]\n");

    assert_eq!(error.message(), "expected string scalar");
}
