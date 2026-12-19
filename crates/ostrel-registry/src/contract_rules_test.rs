use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

use crate::contract_descriptor::test_support::{orders_pool, package};
use crate::contract_ops::{ContractOp, read_contract_ops};
use crate::pipeline::test_support::rules;
use crate::semantic_rules::SemanticRule;
use crate::servability::{Unservable, UnservableLabel};

fn ops(body: &str) -> Vec<ContractOp> {
    let read = read_contract_ops(&orders_pool(body), &package(), rules().policy());
    assert_eq!(read.errors, [], "test options read");
    read.ops
}

#[test]
fn ops_that_satisfy_every_semantic_rule_pass_with_their_warnings() {
    let ops = ops(r"
message M {}
service Orders { rpc Create(M) returns (M) { option (ostrel.op) = { max_redeliveries: 1 }; } }
");

    assert_eq!(
        rules().check_semantics(&ops).map(|warnings| warnings
            .iter()
            .map(|warning| warning.rule)
            .collect::<Vec<_>>()),
        Ok(vec![SemanticRule::RedeliveriesAloOnly])
    );
}

#[test]
fn an_op_breaking_a_semantic_rule_fails_the_check() {
    let ops = ops(r"
message M {}
service Orders { rpc Watch(M) returns (stream M) { option (ostrel.op) = { dispatch: BROADCAST }; } }
");

    assert_eq!(
        rules().check_semantics(&ops).map_err(|errors| errors
            .errors()
            .iter()
            .map(|error| error.rule)
            .collect::<Vec<_>>()),
        Err(vec![SemanticRule::BroadcastRequiresUnary])
    );
}

#[test]
fn an_op_exposed_on_served_labels_is_servable() {
    let ops = ops(r#"
message M {}
service Orders { rpc Create(M) returns (M) { option (ostrel.op) = { expose: ["internal", "public"] }; } }
"#);

    assert_eq!(rules().unservable_labels(&ops[0]), []);
}

#[test]
fn unservable_labels_follow_the_op_exchange_pattern_dispatch_and_effective_expose() {
    let ops = ops(r#"
message M {}
service Orders {
  option (ostrel.service_defaults) = { expose: ["internal", "public"] };
  rpc Chat(stream M) returns (stream M);
}
"#);

    assert_eq!(
        rules().unservable_labels(&ops[0]),
        [UnservableLabel {
            label: "public".to_owned(),
            reason: Unservable::ExchangePatternUnsupported {
                exchange_pattern: ExchangePattern::Channel,
                dispatch: Dispatch::Unicast,
            },
        }]
    );
}
