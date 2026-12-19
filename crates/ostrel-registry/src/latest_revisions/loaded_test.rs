use std::sync::Arc;

use ostrel_backend::types::{Revision, RevisionMeta, RevisionNumber};
use ostrel_config::ClusterConfig;
use ostrel_gateway_proto::identifiers::Ts;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use prost_reflect::DescriptorPool;

use super::*;
use crate::contract_descriptor::test_support::{op, package};
use crate::contract_ops::OptionsError;
use crate::pipeline::test_support::{CLUSTER_YAML, orders_set, rules, rules_of};
use crate::semantic_rules::SemanticRule;
use crate::servability::{Unservable, UnservableLabel};
use crate::test_backend::revision_write;

/// Revision `number` of the `acme.orders.v1` contract `body`, as the Backend returns it.
pub(crate) fn stored(body: &str, number: u32) -> Revision {
    let write = revision_write(&package(), &orders_set(body));
    Revision {
        meta: RevisionMeta {
            package: write.package,
            revision: RevisionNumber::try_from(number).unwrap(),
            content_hash: write.content_hash,
            pushed_by: write.pushed_by,
            pushed_at: Ts::UNIX_EPOCH,
            forced: write.forced,
            change_summary: write.change_summary,
        },
        descriptor_set: write.descriptor_set,
    }
}

/// The test cluster with `extra` appended to its config.
fn rules_with(extra: &str) -> Arc<ContractRules> {
    rules_of(
        &ClusterConfig::from_yaml(&format!("{CLUSTER_YAML}{extra}")).expect("test config parses"),
    )
}

fn load(body: &str, rules: &ContractRules) -> LoadedRevision {
    LoadedRevision::load(&stored(body, 1), rules).expect("test revision loads")
}

const TWO_OPS: &str = r#"
message M {}
service Orders {
  rpc Create(M) returns (M);
  rpc Slow(M) returns (M) { option (ostrel.op) = { timeout: "2m" }; }
}
"#;

#[test]
fn a_loaded_revision_keeps_its_metadata_pool_and_ops() {
    let revision = stored(TWO_OPS, 1);

    let loaded = LoadedRevision::load(&revision, &rules()).unwrap();

    assert_eq!(
        (
            loaded.meta(),
            loaded
                .pool()
                .get_service_by_name("acme.orders.v1.Orders")
                .is_some(),
            loaded
                .ops()
                .map(|op| op.id().to_string())
                .collect::<Vec<_>>(),
        ),
        (
            &revision.meta,
            true,
            vec![
                "acme.orders.v1.Orders/Create".to_owned(),
                "acme.orders.v1.Orders/Slow".to_owned(),
            ]
        )
    );
}

#[test]
fn ops_valid_under_the_current_config_are_valid_with_their_policy_and_schemas() {
    let loaded = load(TWO_OPS, &rules());
    let create = loaded.op(&op("acme.orders.v1.Orders/Create")).unwrap();

    let OpValidity::Valid(valid) = create.validity() else {
        panic!("Create is valid");
    };
    assert_eq!(
        (
            valid.policy().timeout.value,
            valid.request_schema().message().full_name(),
            valid.response_schema().message().full_name(),
            valid.unservable_labels(),
            loaded.invalid_op_count(),
        ),
        (
            ostrel_config::ConfigDuration::from_secs(30),
            "acme.orders.v1.M",
            "acme.orders.v1.M",
            [].as_slice(),
            0,
        )
    );
}

#[test]
fn an_op_above_a_lowered_cap_is_invalid_and_the_others_stay_valid() {
    let rules = rules_with("caps:\n  max_timeout: 1m\n");
    let loaded = load(TWO_OPS, &rules);
    let slow = loaded.op(&op("acme.orders.v1.Orders/Slow")).unwrap();
    let expected = rules
        .policy()
        .check_caps(
            &load(TWO_OPS, &crate::pipeline::test_support::rules())
                .op(&op("acme.orders.v1.Orders/Slow"))
                .unwrap()
                .policy()
                .unwrap()
                .clone(),
        )
        .unwrap_err();

    assert_eq!(
        (
            slow.validity().invalid_reasons(),
            loaded
                .op(&op("acme.orders.v1.Orders/Create"))
                .unwrap()
                .validity()
                .is_valid(),
            loaded.invalid_op_count(),
        ),
        ([InvalidReason::Caps(expected)].as_slice(), true, 1)
    );
}

#[test]
fn an_op_that_now_breaks_a_semantic_rule_is_invalid() {
    let body = r#"
message M {}
service Orders {
  rpc Create(M) returns (M) { option (ostrel.op) = { idempotency: { key_header: true window: "2h" } }; }
}
"#;
    let rules = rules_with("defaults:\n  op_policy:\n    timeout: 3h\n");

    let loaded = load(body, &rules);
    let reasons = loaded
        .op(&op("acme.orders.v1.Orders/Create"))
        .unwrap()
        .validity()
        .invalid_reasons();

    let [InvalidReason::Semantic(errors)] = reasons else {
        panic!("expected one semantic reason, got {reasons:?}");
    };
    assert_eq!(
        errors
            .errors()
            .iter()
            .map(|error| error.rule)
            .collect::<Vec<_>>(),
        [SemanticRule::DedupWindowLtTimeout]
    );
}

#[test]
fn an_op_breaking_both_semantic_rules_and_caps_lists_both_reasons_in_that_order() {
    let body = r#"
message M {}
service Orders {
  rpc Create(M) returns (M) { option (ostrel.op) = { idempotency: { key_header: true window: "2h" } }; }
}
"#;
    let rules = rules_with(
        "defaults:\n  op_policy:\n    timeout: 3h\ncaps:\n  max_timeout: 4h\n  max_dedup_window: 1h\n",
    );

    let loaded = load(body, &rules);

    assert_eq!(
        loaded
            .op(&op("acme.orders.v1.Orders/Create"))
            .unwrap()
            .validity()
            .invalid_reasons()
            .iter()
            .map(|reason| match reason {
                InvalidReason::Options(_) => "options",
                InvalidReason::Semantic(_) => "semantic",
                InvalidReason::Caps(_) => "caps",
            })
            .collect::<Vec<_>>(),
        ["semantic", "caps"]
    );
}

#[test]
fn an_op_whose_options_no_longer_read_is_invalid_without_a_policy() {
    let body = r#"
message M {}
service Orders { rpc Create(M) returns (M) { option (ostrel.op) = { timeout: "soon" }; } }
"#;

    let loaded = load(body, &rules());
    let create = loaded.op(&op("acme.orders.v1.Orders/Create")).unwrap();

    assert_eq!(
        (
            create.policy().is_none(),
            matches!(
                create.validity().invalid_reasons(),
                [InvalidReason::Options(errors)] if matches!(
                    errors.as_slice(),
                    [OptionsError::Invalid { .. }]
                )
            ),
        ),
        (true, true)
    );
}

#[test]
fn an_op_keeps_the_exchange_pattern_its_rpc_declares_even_when_its_options_do_not_read() {
    let body = r#"
message M {}
service Orders {
  rpc Create(M) returns (M);
  rpc Watch(M) returns (stream M);
  rpc Upload(stream M) returns (M);
  rpc Talk(stream M) returns (stream M);
  rpc Broken(M) returns (M) { option (ostrel.op) = { timeout: "soon" }; }
}
"#;

    let loaded = load(body, &rules());
    let patterns: Vec<_> = loaded
        .ops()
        .map(|op| (op.id().to_string(), op.pattern()))
        .collect();

    assert_eq!(
        patterns,
        [
            (
                "acme.orders.v1.Orders/Create".to_owned(),
                ExchangePattern::RequestResponse
            ),
            (
                "acme.orders.v1.Orders/Watch".to_owned(),
                ExchangePattern::RequestStream
            ),
            (
                "acme.orders.v1.Orders/Upload".to_owned(),
                ExchangePattern::StreamRequest
            ),
            (
                "acme.orders.v1.Orders/Talk".to_owned(),
                ExchangePattern::Channel
            ),
            (
                "acme.orders.v1.Orders/Broken".to_owned(),
                ExchangePattern::RequestResponse
            ),
        ]
    );
}

#[test]
fn the_reasons_an_op_is_invalid_are_listed_as_text_and_a_valid_op_has_none() {
    let rules = rules_with("caps:\n  max_timeout: 1m\n");
    let loaded = load(TWO_OPS, &rules);
    let slow = loaded.op(&op("acme.orders.v1.Orders/Slow")).unwrap();
    let create = loaded.op(&op("acme.orders.v1.Orders/Create")).unwrap();
    let [InvalidReason::Caps(exceeded)] = slow.validity().invalid_reasons() else {
        panic!("the slow op breaks the cap alone");
    };
    let broken = load(
        "message M {}\nservice Orders { rpc Create(M) returns (M) { option (ostrel.op) = { timeout: \"soon\" }; } }",
        &crate::pipeline::test_support::rules(),
    );
    let [InvalidReason::Options(errors)] = broken
        .op(&op("acme.orders.v1.Orders/Create"))
        .unwrap()
        .validity()
        .invalid_reasons()
    else {
        panic!("the options do not read");
    };

    assert_eq!(
        slow.validity().invalid_reason_texts(),
        [exceeded.to_string()]
    );
    assert_eq!(
        broken
            .op(&op("acme.orders.v1.Orders/Create"))
            .unwrap()
            .validity()
            .invalid_reason_texts(),
        errors.iter().map(ToString::to_string).collect::<Vec<_>>()
    );
    assert_eq!(
        create.validity().invalid_reason_texts(),
        Vec::<String>::new()
    );
}

#[test]
fn a_label_no_longer_servable_is_invalid_for_that_label_only() {
    let body = r#"
message M {}
service Orders { rpc Watch(M) returns (stream M) { option (ostrel.op) = { expose: ["internal", "partners"] }; } }
"#;
    let rules = rules_with("");

    let loaded = load(body, &rules);
    let watch = loaded.op(&op("acme.orders.v1.Orders/Watch")).unwrap();

    let OpValidity::Valid(valid) = watch.validity() else {
        panic!("Watch is still valid via `internal`");
    };
    assert_eq!(
        (
            valid.unservable_labels(),
            watch.validity().is_servable_via("internal"),
            watch.validity().is_servable_via("partners"),
            loaded.invalid_op_count(),
        ),
        (
            [UnservableLabel {
                label: "partners".to_owned(),
                reason: Unservable::NoListener,
            }]
            .as_slice(),
            true,
            false,
            0,
        )
    );
}

#[test]
fn an_invalid_op_is_servable_via_no_label() {
    let rules = rules_with("caps:\n  max_timeout: 1m\n");
    let loaded = load(TWO_OPS, &rules);

    assert!(
        !loaded
            .op(&op("acme.orders.v1.Orders/Slow"))
            .unwrap()
            .validity()
            .is_servable_via("internal")
    );
}

#[test]
fn deprecation_comes_from_the_rpc_or_its_service() {
    let body = r"
message M {}
service Orders {
  rpc Create(M) returns (M) { option deprecated = true; }
  rpc Cancel(M) returns (M);
}
service Legacy {
  option deprecated = true;
  rpc Purge(M) returns (M);
}
";

    let loaded = load(body, &rules());

    assert_eq!(
        loaded
            .ops()
            .map(|op| (op.id().to_string(), op.is_deprecated()))
            .collect::<Vec<_>>(),
        [
            ("acme.orders.v1.Orders/Create".to_owned(), true),
            ("acme.orders.v1.Orders/Cancel".to_owned(), false),
            ("acme.orders.v1.Legacy/Purge".to_owned(), true),
        ]
    );
}

#[test]
fn a_revision_whose_descriptor_set_does_not_decode_fails_to_load() {
    let mut revision = stored(TWO_OPS, 3);
    revision.descriptor_set = bytes::Bytes::from_static(b"garbage");
    let reason = DescriptorPool::decode(b"garbage".as_slice())
        .unwrap_err()
        .to_string();

    assert_eq!(
        LoadedRevision::load(&revision, &rules()).map(|_| ()),
        Err(RevisionLoadError {
            package: package(),
            revision: RevisionNumber::try_from(3).unwrap(),
            reason,
        })
    );
}
