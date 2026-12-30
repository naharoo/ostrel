use std::collections::BTreeSet;

use std::num::NonZeroU32;

use ostrel_backend::types::{CallFilter, CallState, Page, StateFilter};

use super::*;
use crate::breaking_changes::{BreakingChangeKind, BreakingRule, ContractDescriptors};
use crate::contract_descriptor::ElementPath;
use crate::contract_descriptor::test_support::{op, orders_pool, package};
use crate::pipeline::test_support::{V1, V1_ADDITIVE, V1_BREAKING, V1_WITHOUT_CANCEL, rules};
use crate::test_backend::FakeBackend;

fn contract(body: &str) -> ContractDescriptors {
    ContractDescriptors::read(orders_pool(body), &package(), rules().policy()).unwrap()
}

fn in_use(ops: &[&str]) -> BTreeSet<OpId> {
    ops.iter().map(|text| op(text)).collect()
}

const CANCEL: &str = "acme.orders.v1.Orders/Cancel";
const CREATE: &str = "acme.orders.v1.Orders/Create";

#[tokio::test]
async fn an_op_with_a_live_registration_is_in_use() {
    let backend = FakeBackend::new();
    backend.add_member(&op(CANCEL), "eu");

    assert_eq!(
        ops_in_use(&backend, &[op(CANCEL), op(CREATE)])
            .await
            .unwrap(),
        in_use(&[CANCEL])
    );
}

#[tokio::test]
async fn an_op_is_never_found_not_in_use_when_the_listing_of_its_calls_fails() {
    let backend = FakeBackend::new();
    backend.add_call(&op(CANCEL), CallState::Running);
    backend.fail_calls(1);

    let refused = ops_in_use(&backend, &[op(CANCEL)]).await;

    assert!(
        matches!(refused, Err(BackendError::NotExecuted { .. })),
        "a partial or empty answer would let a contract lose an op that is in use: {refused:?}"
    );
}

#[tokio::test]
async fn an_op_with_a_non_terminal_call_in_any_state_is_in_use() {
    for state in [
        CallState::Admitted,
        CallState::Waiting,
        CallState::Queued,
        CallState::Running,
        CallState::Backoff,
    ] {
        let backend = FakeBackend::new();
        backend.add_call(&op(CANCEL), state);

        assert_eq!(
            ops_in_use(&backend, &[op(CANCEL)]).await.unwrap(),
            in_use(&[CANCEL]),
            "a {state:?} call keeps its op in use"
        );
    }
}

#[tokio::test]
async fn an_op_without_registrations_is_looked_up_with_one_listing_of_its_non_terminal_calls() {
    let backend = FakeBackend::new();

    ops_in_use(&backend, &[op(CANCEL)]).await.unwrap();

    assert_eq!(
        backend.calls_queries(),
        [(
            CallFilter {
                op: Some(op(CANCEL)),
                state: Some(StateFilter::NonTerminal),
                ..CallFilter::default()
            },
            Page {
                after: None,
                limit: NonZeroU32::MIN,
            }
        )]
    );
}

#[tokio::test]
async fn an_op_is_looked_up_with_one_listing_of_its_registrations_of_one_item() {
    let backend = FakeBackend::new();

    ops_in_use(&backend, &[op(CANCEL)]).await.unwrap();

    assert_eq!(
        backend.registrations_queries(),
        [(
            RegFilter {
                op: Some(op(CANCEL)),
                ..RegFilter::default()
            },
            Page {
                after: None,
                limit: NonZeroU32::MIN,
            }
        )]
    );
}

#[tokio::test]
async fn an_op_whose_only_registration_has_lapsed_is_not_in_use() {
    let backend = FakeBackend::new();
    backend.add_lapsed_member(&op(CANCEL), "eu");

    assert_eq!(
        ops_in_use(&backend, &[op(CANCEL)]).await.unwrap(),
        BTreeSet::new()
    );
    assert_eq!(
        backend.calls_queries().len(),
        1,
        "so its calls are looked at"
    );
}

#[tokio::test]
async fn an_op_with_a_live_registration_lists_no_calls() {
    let backend = FakeBackend::new();
    backend.add_member(&op(CANCEL), "eu");

    ops_in_use(&backend, &[op(CANCEL)]).await.unwrap();

    assert_eq!(backend.calls_queries(), []);
}

#[tokio::test]
async fn an_op_with_only_completed_calls_and_no_registration_is_not_in_use() {
    let backend = FakeBackend::new();
    backend.add_call(&op(CANCEL), CallState::Completed);

    assert_eq!(
        ops_in_use(&backend, &[op(CANCEL)]).await.unwrap(),
        BTreeSet::new()
    );
}

#[tokio::test]
async fn no_op_asked_about_is_no_op_in_use() {
    assert_eq!(
        ops_in_use(&FakeBackend::new(), &[]).await.unwrap(),
        BTreeSet::new()
    );
}

#[test]
fn a_compatible_revision_passes_and_lists_no_forced_change() {
    assert_eq!(
        judge(
            &contract(V1),
            &contract(V1_ADDITIVE),
            &BTreeSet::new(),
            PushMode::Normal
        ),
        Ok(BreakingVerdict {
            removed_ops: vec![],
            forced_changes: vec![],
        })
    );
}

#[test]
fn removing_an_op_not_in_use_passes_and_is_recorded() {
    assert_eq!(
        judge(
            &contract(V1_ADDITIVE),
            &contract(V1_WITHOUT_CANCEL),
            &BTreeSet::new(),
            PushMode::Normal
        ),
        Ok(BreakingVerdict {
            removed_ops: vec![op(CANCEL)],
            forced_changes: vec![],
        })
    );
}

fn type_change() -> BreakingChange {
    BreakingChange {
        path: ElementPath::literal("acme.orders.v1.Order.id"),
        kind: BreakingChangeKind::FieldTypeChanged {
            old: crate::breaking_changes::FieldType::Scalar(
                crate::breaking_changes::ScalarType::String,
            ),
            new: crate::breaking_changes::FieldType::Scalar(
                crate::breaking_changes::ScalarType::Int64,
            ),
        },
    }
}

#[test]
fn breaking_changes_fail_a_normal_push() {
    assert_eq!(
        judge(
            &contract(V1),
            &contract(V1_BREAKING),
            &BTreeSet::new(),
            PushMode::Normal
        )
        .map_err(|changes| changes.as_slice().to_vec()),
        Err(vec![type_change()])
    );
}

#[test]
fn force_overrides_breaking_changes_and_lists_them() {
    assert_eq!(
        judge(
            &contract(V1),
            &contract(V1_BREAKING),
            &BTreeSet::new(),
            PushMode::Force
        ),
        Ok(BreakingVerdict {
            removed_ops: vec![],
            forced_changes: vec![type_change()],
        })
    );
}

#[test]
fn removing_an_op_in_use_fails_even_a_forced_push() {
    let rpc_deleted = BreakingChange {
        path: ElementPath::literal(CANCEL),
        kind: BreakingChangeKind::RpcDeleted,
    };

    assert_eq!(
        [PushMode::Normal, PushMode::Force].map(|mode| judge(
            &contract(V1_ADDITIVE),
            &contract(V1_WITHOUT_CANCEL),
            &in_use(&[CANCEL]),
            mode
        )
        .map_err(|changes| changes.as_slice().to_vec())),
        [Err(vec![rpc_deleted.clone()]), Err(vec![rpc_deleted])]
    );
}

#[test]
fn a_forced_push_that_also_removes_an_op_in_use_reports_only_the_removal() {
    let breaking_and_removing = r"
message Order { int64 id = 1; string note = 2; }
message Created { string id = 1; }
service Orders { rpc Create(Order) returns (Created); }
";

    assert_eq!(
        judge(
            &contract(V1_ADDITIVE),
            &contract(breaking_and_removing),
            &in_use(&[CANCEL]),
            PushMode::Force
        )
        .map_err(|changes| changes
            .as_slice()
            .iter()
            .map(BreakingChange::rule)
            .collect::<Vec<_>>()),
        Err(vec![BreakingRule::RpcDeleted])
    );
}
