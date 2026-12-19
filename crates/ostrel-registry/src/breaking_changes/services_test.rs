use std::collections::BTreeSet;

use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

use super::*;
use crate::breaking_changes::test_support::path;
use crate::breaking_changes::{BreakingChange, BreakingChangeKind};
use crate::contract_descriptor::test_support::op;

const CREATE: &str = "acme.orders.v1.Orders/Create";

fn create() -> ContractOp {
    ContractOp {
        request: "acme.orders.v1.CreateRequest".to_owned(),
        response: "acme.orders.v1.CreateResponse".to_owned(),
        exchange_pattern: ExchangePattern::RequestResponse,
        dispatch: Dispatch::Unicast,
        declared_errors: vec!["acme.orders.v1.OrderAlreadyExists".to_owned()],
    }
}

fn change(kind: BreakingChangeKind) -> BreakingChange {
    BreakingChange {
        path: path(CREATE),
        kind,
    }
}

#[test]
fn unchanged_op_has_no_changes() {
    assert_eq!(
        op_changes(&op(CREATE), &create(), Some(&create()), &BTreeSet::new()),
        Vec::new()
    );
}

#[test]
fn changed_declared_errors_are_allowed() {
    let new = ContractOp {
        declared_errors: Vec::new(),
        ..create()
    };

    assert_eq!(
        op_changes(&op(CREATE), &create(), Some(&new), &BTreeSet::new()),
        Vec::new()
    );
}

#[test]
fn changed_request_type_is_rpc_types_changed() {
    let new = ContractOp {
        request: "acme.orders.v1.NewRequest".to_owned(),
        ..create()
    };

    assert_eq!(
        op_changes(&op(CREATE), &create(), Some(&new), &BTreeSet::new()),
        vec![change(BreakingChangeKind::RpcTypesChanged {
            old_request: "acme.orders.v1.CreateRequest".to_owned(),
            old_response: "acme.orders.v1.CreateResponse".to_owned(),
            new_request: "acme.orders.v1.NewRequest".to_owned(),
            new_response: "acme.orders.v1.CreateResponse".to_owned(),
        })]
    );
}

#[test]
fn changed_response_type_is_rpc_types_changed() {
    let new = ContractOp {
        response: "acme.orders.v1.NewResponse".to_owned(),
        ..create()
    };

    assert_eq!(
        op_changes(&op(CREATE), &create(), Some(&new), &BTreeSet::new()),
        vec![change(BreakingChangeKind::RpcTypesChanged {
            old_request: "acme.orders.v1.CreateRequest".to_owned(),
            old_response: "acme.orders.v1.CreateResponse".to_owned(),
            new_request: "acme.orders.v1.CreateRequest".to_owned(),
            new_response: "acme.orders.v1.NewResponse".to_owned(),
        })]
    );
}

#[test]
fn changed_stream_keywords_are_exchange_pattern_changed() {
    let new = ContractOp {
        exchange_pattern: ExchangePattern::Channel,
        ..create()
    };

    assert_eq!(
        op_changes(&op(CREATE), &create(), Some(&new), &BTreeSet::new()),
        vec![change(BreakingChangeKind::ExchangePatternChanged {
            old: ExchangePattern::RequestResponse,
            new: ExchangePattern::Channel,
        })]
    );
}

#[test]
fn changed_effective_dispatch_is_dispatch_changed() {
    let new = ContractOp {
        dispatch: Dispatch::Broadcast,
        ..create()
    };

    assert_eq!(
        op_changes(&op(CREATE), &create(), Some(&new), &BTreeSet::new()),
        vec![change(BreakingChangeKind::DispatchChanged {
            old: Dispatch::Unicast,
            new: Dispatch::Broadcast,
        })]
    );
}

#[test]
fn every_op_change_is_reported_in_rule_order() {
    let new = ContractOp {
        request: "acme.orders.v1.NewRequest".to_owned(),
        exchange_pattern: ExchangePattern::StreamRequest,
        dispatch: Dispatch::Broadcast,
        ..create()
    };

    assert_eq!(
        op_changes(&op(CREATE), &create(), Some(&new), &BTreeSet::new())
            .iter()
            .map(BreakingChange::rule)
            .collect::<Vec<_>>(),
        vec![
            crate::breaking_changes::BreakingRule::RpcTypesChanged,
            crate::breaking_changes::BreakingRule::ExchangePatternChanged,
            crate::breaking_changes::BreakingRule::DispatchChanged,
        ]
    );
}

#[test]
fn removed_op_without_use_is_allowed() {
    assert_eq!(
        op_changes(
            &op(CREATE),
            &create(),
            None,
            &BTreeSet::from([op("acme.orders.v1.Orders/Cancel")])
        ),
        Vec::new()
    );
}

#[test]
fn removed_op_in_use_is_rpc_deleted() {
    assert_eq!(
        op_changes(&op(CREATE), &create(), None, &BTreeSet::from([op(CREATE)])),
        vec![change(BreakingChangeKind::RpcDeleted)]
    );
}

#[test]
fn an_op_in_use_that_still_exists_is_compared_as_usual() {
    assert_eq!(
        op_changes(
            &op(CREATE),
            &create(),
            Some(&create()),
            &BTreeSet::from([op(CREATE)])
        ),
        Vec::new()
    );
}
