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
    policy.stream.window_bytes = from_op(ByteSize::from_kib(8));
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
