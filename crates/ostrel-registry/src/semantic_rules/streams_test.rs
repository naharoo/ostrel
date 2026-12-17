use ostrel_config::{ByteSize, ConfigDuration};

use super::*;
use crate::op_policy::{EffectiveOpPolicy, SourceLayer, Sourced, builtin_policy};
use crate::semantic_rules::SemanticRule;
use crate::semantic_rules::test_contracts::{described, fixture_method, from_op};

fn op_violations(name: &str, policy: &EffectiveOpPolicy) -> Vec<SemanticViolation> {
    let method = fixture_method(name);
    violations(&ResolvedOp::new(&method, policy))
}

/// One policy per stream option, each setting only that option on the op.
fn each_stream_option_set_on_the_op() -> Vec<EffectiveOpPolicy> {
    let mut policies = Vec::new();
    let mut policy = builtin_policy();
    policy.stream.window_items = from_op(8);
    policies.push(policy);
    let mut policy = builtin_policy();
    policy.stream.window_bytes = from_op(ByteSize::from_mib(8));
    policies.push(policy);
    let mut policy = builtin_policy();
    policy.stream.max_item_bytes = from_op(ByteSize::from_kib(8));
    policies.push(policy);
    let mut policy = builtin_policy();
    policy.stream.max_items = from_op(Some(8));
    policies.push(policy);
    let mut policy = builtin_policy();
    policy.stream.idle_timeout = from_op(ConfigDuration::from_secs(8));
    policies.push(policy);
    let mut policy = builtin_policy();
    policy.stream.validate_items = from_op(false);
    policies.push(policy);
    policies
}

#[test]
fn request_response_op_without_stream_options_passes() {
    assert_eq!(op_violations("Create", &builtin_policy()), []);
}

#[test]
fn stream_options_on_streaming_ops_pass() {
    for policy in each_stream_option_set_on_the_op() {
        for name in ["Watch", "Upload", "Chat"] {
            assert_eq!(op_violations(name, &policy), [], "rpc {name}");
        }
    }
}

#[test]
fn any_stream_option_set_on_a_request_response_op_is_a_warning() {
    for policy in each_stream_option_set_on_the_op() {
        assert_eq!(
            described(&op_violations("Create", &policy)),
            [(
                SemanticRule::StreamOptionsStreamingOnly,
                "acme.orders.v1.Orders/Create#ostrel.op.stream",
                "`stream` options are ignored on a `REQUEST_RESPONSE` op"
            )]
        );
    }
}

#[test]
fn several_stream_options_on_a_request_response_op_are_one_warning() {
    let mut policy = builtin_policy();
    policy.stream.window_items = from_op(8);
    policy.stream.validate_items = from_op(false);

    assert_eq!(op_violations("Create", &policy).len(), 1);
}

#[test]
fn stream_options_inherited_by_a_request_response_op_are_not_a_warning() {
    for source in [
        SourceLayer::Builtin,
        SourceLayer::Cluster,
        SourceLayer::Service,
    ] {
        let mut policy = builtin_policy();
        policy.stream.window_items = Sourced::new(8, source);
        policy.stream.idle_timeout = Sourced::new(ConfigDuration::from_secs(8), source);

        assert_eq!(op_violations("Create", &policy), [], "source {source}");
    }
}

/// Each violation as the code of its rule, its path and its message.
fn coded(violations: &[SemanticViolation]) -> Vec<(&'static str, &str, &str)> {
    violations
        .iter()
        .map(|violation| {
            (
                violation.rule.code(),
                violation.path.as_str(),
                violation.message.as_str(),
            )
        })
        .collect()
}

fn window_of(items: u32, source: SourceLayer) -> EffectiveOpPolicy {
    let mut policy = builtin_policy();
    policy.stream.window_items = Sourced::new(items, source);
    policy
}

#[test]
fn a_streaming_op_with_no_window_of_items_breaks_stream_window_items() {
    let policy = window_of(0, SourceLayer::Op);

    for (name, pattern) in [
        ("Watch", "REQUEST_STREAM"),
        ("Upload", "STREAM_REQUEST"),
        ("Chat", "CHANNEL"),
    ] {
        assert_eq!(
            coded(&op_violations(name, &policy)),
            [(
                "STREAM_WINDOW_ITEMS",
                format!("acme.orders.v1.Orders/{name}#ostrel.op.stream.window_items").as_str(),
                format!(
                    "the `{pattern}` exchange pattern needs `stream.window_items` of at least 1, not 0"
                )
                .as_str()
            )],
            "rpc {name}"
        );
    }
}

#[test]
fn a_streaming_op_with_a_window_of_one_item_passes() {
    let policy = window_of(1, SourceLayer::Op);

    for name in ["Watch", "Upload", "Chat"] {
        assert_eq!(coded(&op_violations(name, &policy)), [], "rpc {name}");
    }
}

#[test]
fn a_request_response_op_with_no_window_of_items_is_not_judged_by_it() {
    for source in [
        SourceLayer::Builtin,
        SourceLayer::Cluster,
        SourceLayer::Service,
    ] {
        assert_eq!(
            coded(&op_violations("Create", &window_of(0, source))),
            [],
            "source {source}"
        );
    }
}

#[test]
fn a_window_of_no_items_points_at_the_layer_that_set_it() {
    assert_eq!(
        coded(&op_violations("Watch", &window_of(0, SourceLayer::Service))),
        [(
            "STREAM_WINDOW_ITEMS",
            "acme.orders.v1.Orders#ostrel.service_defaults.stream.window_items",
            "the `REQUEST_STREAM` exchange pattern needs `stream.window_items` of at least 1, not 0"
        )]
    );
    assert_eq!(
        coded(&op_violations("Watch", &window_of(0, SourceLayer::Cluster))),
        [(
            "STREAM_WINDOW_ITEMS",
            "acme.orders.v1.Orders/Watch#ostrel.op.stream.window_items",
            "the `REQUEST_STREAM` exchange pattern needs `stream.window_items` of at least 1, not 0"
        )]
    );
}

fn window_of_bytes(window: u64, max_item: u64, source: SourceLayer) -> EffectiveOpPolicy {
    let mut policy = builtin_policy();
    policy.stream.window_bytes = Sourced::new(ByteSize::from_bytes(window), source);
    policy.stream.max_item_bytes = Sourced::new(ByteSize::from_bytes(max_item), SourceLayer::Op);
    policy
}

#[test]
fn a_streaming_op_whose_window_of_bytes_is_below_its_largest_item_breaks_stream_window_bytes() {
    let policy = window_of_bytes(1023, 1024, SourceLayer::Op);

    for (name, pattern) in [
        ("Watch", "REQUEST_STREAM"),
        ("Upload", "STREAM_REQUEST"),
        ("Chat", "CHANNEL"),
    ] {
        assert_eq!(
            coded(&op_violations(name, &policy)),
            [(
                "STREAM_WINDOW_BYTES",
                format!("acme.orders.v1.Orders/{name}#ostrel.op.stream.window_bytes").as_str(),
                format!(
                    "the `{pattern}` exchange pattern needs `stream.window_bytes` of at least `stream.max_item_bytes`, 1024 bytes, not 1023"
                )
                .as_str()
            )],
            "rpc {name}"
        );
    }
}

#[test]
fn a_window_of_none_breaks_the_rule_even_when_the_largest_item_is_none_too() {
    assert_eq!(
        coded(&op_violations(
            "Chat",
            &window_of_bytes(0, 0, SourceLayer::Op)
        ))
        .iter()
        .map(|(code, _, _)| *code)
        .collect::<Vec<_>>(),
        ["STREAM_WINDOW_BYTES"]
    );
}

#[test]
fn a_window_of_bytes_exactly_the_largest_item_passes_and_a_window_of_none_does_not() {
    assert_eq!(
        coded(&op_violations(
            "Chat",
            &window_of_bytes(1024, 1024, SourceLayer::Op)
        )),
        []
    );
    assert_eq!(
        coded(&op_violations(
            "Chat",
            &window_of_bytes(0, 1, SourceLayer::Op)
        ))
        .iter()
        .map(|(code, _, _)| *code)
        .collect::<Vec<_>>(),
        ["STREAM_WINDOW_BYTES"],
        "a window of zero bytes sends no item, even of one byte"
    );
}

#[test]
fn a_request_response_op_has_no_window_to_break() {
    let mut policy = builtin_policy();
    policy.stream.window_bytes = Sourced::new(ByteSize::from_bytes(1), SourceLayer::Builtin);
    policy.stream.max_item_bytes = Sourced::new(ByteSize::from_bytes(1024), SourceLayer::Builtin);

    assert_eq!(coded(&op_violations("Create", &policy)), []);
}

#[test]
fn the_window_of_bytes_is_reported_at_the_layer_that_supplied_it() {
    let policy = window_of_bytes(8, 1024, SourceLayer::Service);

    assert_eq!(
        coded(&op_violations("Watch", &policy))
            .iter()
            .map(|(_, path, _)| path.to_string())
            .collect::<Vec<_>>(),
        ["acme.orders.v1.Orders#ostrel.service_defaults.stream.window_bytes"]
    );
}
