use ostrel_backend::types::RevisionNumber;
use ostrel_registry::structural_diff::{ChangeKind, ElementKind};

use super::*;
use crate::test_backend::{FailingMethod, FakeBackend};
use crate::test_support::{backend_clock, orders_revision, synced_revisions};

const WIDE: &str = r"
message CreateOrder { string sku = 1; uint32 quantity = 2; }
message Order { string id = 1; }
service Orders { rpc Create(CreateOrder) returns (Order); }
";

const NARROW: &str = r"
message CreateOrder { string sku = 1; }
message Order { string id = 1; }
message Extra { string note = 1; }
service Orders { rpc Create(CreateOrder) returns (Order); }
";

const TWO_OPS: &str = r"
message CreateOrder { string sku = 1; }
message Order { string id = 1; }
service Orders {
  rpc Create(CreateOrder) returns (Order);
  rpc Cancel(CreateOrder) returns (Order);
}
";

const ONE_OP: &str = r"
message CreateOrder { string sku = 1; }
message Order { string id = 1; }
service Orders { rpc Create(CreateOrder) returns (Order); }
";

const GARBLED: &str = r#"
message CreateOrder { string sku = 1; }
message Order { string id = 1; }
service Orders { rpc Create(CreateOrder) returns (Order) { option (ostrel.op) = { timeout: "soon" }; } }
"#;

fn package() -> ContractPackage {
    "acme.orders.v1".parse().unwrap()
}

fn number(number: u32) -> RevisionNumber {
    RevisionNumber::try_from(number).unwrap()
}

async fn held(bodies: &[&str]) -> (FakeBackend, LatestRevisions) {
    let backend = FakeBackend::new(backend_clock());
    for (index, body) in bodies.iter().enumerate() {
        backend.store_revision(orders_revision(body, u32::try_from(index + 1).unwrap()));
    }
    let latest = std::sync::Arc::into_inner(synced_revisions(&backend).await)
        .expect("the test holds the only handle");
    (backend, latest)
}

fn structural(diff: &RevisionDiff) -> Vec<(ElementKind, String, ChangeKind)> {
    diff.structural
        .changes()
        .iter()
        .map(|change| (change.element, change.name.clone(), change.change))
        .collect()
}

#[tokio::test]
async fn the_diff_runs_from_the_revision_it_is_against_to_the_revision_it_is_of() {
    let (backend, latest) = held(&[WIDE, NARROW]).await;

    let diff = diff_revisions(&latest, &backend, &package(), number(2), number(1))
        .await
        .unwrap()
        .unwrap();

    assert_eq!((diff.new, diff.old), (number(2), number(1)));
    assert_eq!(
        diff.breaking,
        vec![BreakingEntry {
            rule: "FIELD_DELETED",
            path: "acme.orders.v1.CreateOrder.quantity".to_owned(),
            detail: "field 2 was deleted without reserving both its number and its name".to_owned(),
        }]
    );
    assert_eq!(
        structural(&diff),
        vec![
            (
                ElementKind::Message,
                "acme.orders.v1.Extra".to_owned(),
                ChangeKind::Added
            ),
            (
                ElementKind::Field,
                "acme.orders.v1.CreateOrder.quantity".to_owned(),
                ChangeKind::Removed
            ),
        ]
    );
}

#[tokio::test]
async fn an_op_a_revision_deletes_is_breaking_as_a_push_would_find_it_in_use() {
    let (backend, latest) = held(&[TWO_OPS, ONE_OP]).await;

    let diff = diff_revisions(&latest, &backend, &package(), number(2), number(1))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(
        diff.breaking,
        vec![BreakingEntry {
            rule: "RPC_DELETED",
            path: "acme.orders.v1.Orders/Cancel".to_owned(),
            detail: "the op was removed while it has live registrations or non-terminal calls"
                .to_owned(),
        }]
    );
}

#[tokio::test]
async fn the_same_two_revisions_the_other_way_round_add_the_field_and_break_nothing() {
    let (backend, latest) = held(&[WIDE, NARROW]).await;

    let diff = diff_revisions(&latest, &backend, &package(), number(1), number(2))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(diff.breaking, Vec::<BreakingEntry>::new());
    assert_eq!(
        structural(&diff),
        vec![
            (
                ElementKind::Message,
                "acme.orders.v1.Extra".to_owned(),
                ChangeKind::Removed
            ),
            (
                ElementKind::Field,
                "acme.orders.v1.CreateOrder.quantity".to_owned(),
                ChangeKind::Added
            ),
        ]
    );
}

#[tokio::test]
async fn a_revision_against_itself_differs_in_nothing() {
    let (backend, latest) = held(&[WIDE, NARROW]).await;

    for revision in [1, 2] {
        let diff = diff_revisions(
            &latest,
            &backend,
            &package(),
            number(revision),
            number(revision),
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(diff.breaking, Vec::<BreakingEntry>::new(), "{revision}");
        assert!(diff.structural.changes().is_empty(), "{revision}");
    }
}

#[tokio::test]
async fn a_revision_nobody_pushed_on_either_side_is_not_found() {
    let (backend, latest) = held(&[WIDE, NARROW]).await;

    for (new, old) in [(3, 1), (1, 3)] {
        let diff = diff_revisions(&latest, &backend, &package(), number(new), number(old))
            .await
            .unwrap();

        assert!(diff.is_none(), "{new} against {old}");
    }
}

#[tokio::test]
async fn a_package_the_node_does_not_hold_is_not_found() {
    let (backend, latest) = held(&[WIDE]).await;

    let diff = diff_revisions(
        &latest,
        &backend,
        &"acme.other.v1".parse().unwrap(),
        number(1),
        number(1),
    )
    .await
    .unwrap();

    assert!(diff.is_none());
}

#[tokio::test]
async fn a_revision_whose_options_do_not_resolve_under_the_config_cannot_be_checked() {
    let (backend, latest) = held(&[WIDE, GARBLED]).await;

    let refused = diff_revisions(&latest, &backend, &package(), number(2), number(1))
        .await
        .unwrap_err();

    assert!(
        matches!(&refused, DiffError::Unreadable { revision, .. } if *revision == number(2)),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_backend_that_cannot_read_a_revision_fails_the_diff() {
    let (backend, latest) = held(&[WIDE, NARROW]).await;
    backend.fail(FailingMethod::Revision, 1);

    let refused = diff_revisions(&latest, &backend, &package(), number(1), number(2))
        .await
        .unwrap_err();

    assert!(matches!(refused, DiffError::Backend(_)), "{refused:?}");
}
