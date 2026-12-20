use ostrel_backend::types::RevisionNumber;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

use super::*;
use crate::test_backend::{FailingMethod, FakeBackend};
use crate::test_support::{backend_clock, orders_revision, synced_revisions};

const SMALL: &str = r#"
message CreateOrder { string sku = 1; }
message Order { string id = 1; }
service Orders {
  rpc Create(CreateOrder) returns (Order);
  rpc Watch(CreateOrder) returns (stream Order);
  rpc Legacy(CreateOrder) returns (Order) { option deprecated = true; }
  rpc Garbled(CreateOrder) returns (Order) { option (ostrel.op) = { timeout: "soon" }; }
}
"#;

const SMALLER: &str = r"
message CreateOrder { string sku = 1; }
message Order { string id = 1; }
service Orders {
  rpc Create(CreateOrder) returns (Order);
}
";

fn package() -> ContractPackage {
    "acme.orders.v1".parse().unwrap()
}

fn number(number: u32) -> RevisionNumber {
    RevisionNumber::try_from(number).unwrap()
}

async fn two_revisions() -> (FakeBackend, LatestRevisions) {
    let backend = FakeBackend::new(backend_clock());
    backend.store_revision(orders_revision(SMALL, 1));
    backend.store_revision(orders_revision(SMALLER, 2));
    let latest =
        Arc::into_inner(synced_revisions(&backend).await).expect("the test holds the only handle");
    (backend, latest)
}

fn ids(view: &ContractView) -> Vec<String> {
    view.ops.iter().map(|op| op.id.to_string()).collect()
}

#[tokio::test]
async fn a_node_that_holds_no_contract_lists_none_and_finds_none() {
    let latest = LatestRevisions::new(crate::test_support::rules());

    assert!(list_contracts(&latest).is_empty());
    assert!(find_contract(&latest, &package()).is_none());
}

#[tokio::test]
async fn a_contract_is_listed_as_its_latest_revision_with_its_ops_in_declaration_order() {
    let backend = FakeBackend::new(backend_clock());
    backend.store_revision(orders_revision(SMALL, 1));
    let latest =
        Arc::into_inner(synced_revisions(&backend).await).expect("the test holds the only handle");

    let listed = list_contracts(&latest);

    assert_eq!(listed.len(), 1);
    let view = &listed[0];
    assert_eq!(view.package, package());
    assert_eq!(view.revision, number(1));
    assert_eq!(view.pushed_by, "orders-team");
    assert!(!view.forced);
    assert!(
        view.content_hash.starts_with("sha256:"),
        "{}",
        view.content_hash
    );
    assert_eq!(
        ids(view),
        vec![
            "acme.orders.v1.Orders/Create",
            "acme.orders.v1.Orders/Watch",
            "acme.orders.v1.Orders/Legacy",
            "acme.orders.v1.Orders/Garbled",
        ]
    );
    let shown: Vec<(ExchangePattern, bool, bool)> = view
        .ops
        .iter()
        .map(|op| (op.pattern, op.deprecated, op.valid))
        .collect();
    assert_eq!(
        shown,
        vec![
            (ExchangePattern::RequestResponse, false, true),
            (ExchangePattern::RequestStream, false, true),
            (ExchangePattern::RequestResponse, true, true),
            (ExchangePattern::RequestResponse, false, false),
        ]
    );
}

#[tokio::test]
async fn a_contract_shows_its_latest_revision_and_never_an_older_one() {
    let (_backend, latest) = two_revisions().await;

    let view = find_contract(&latest, &package()).unwrap();

    assert_eq!(view.revision, number(2));
    assert_eq!(ids(&view), vec!["acme.orders.v1.Orders/Create"]);
}

#[tokio::test]
async fn a_package_the_node_does_not_hold_is_not_found() {
    let (_backend, latest) = two_revisions().await;

    assert!(find_contract(&latest, &"acme.other.v1".parse().unwrap()).is_none());
}

#[tokio::test]
async fn the_revisions_of_a_contract_are_listed_oldest_first_with_who_pushed_them() {
    let (backend, _latest) = two_revisions().await;

    let listed = list_revisions(&backend, &package()).await.unwrap().unwrap();

    let numbers: Vec<u32> = listed.iter().map(|meta| meta.revision.get()).collect();
    assert_eq!(numbers, vec![1, 2]);
    assert_eq!(listed[0].pushed_by, "orders-team");
}

#[tokio::test]
async fn a_package_with_no_revision_has_no_history() {
    let (backend, _latest) = two_revisions().await;

    assert_eq!(
        list_revisions(&backend, &"acme.other.v1".parse().unwrap())
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn a_backend_that_cannot_list_revisions_fails_the_listing() {
    let (backend, _latest) = two_revisions().await;
    backend.fail(FailingMethod::Revisions, 1);

    assert!(list_revisions(&backend, &package()).await.is_err());
}

#[tokio::test]
async fn an_older_revision_is_read_as_it_was_with_its_own_ops() {
    let (backend, latest) = two_revisions().await;

    let view = find_revision(&latest, &backend, &package(), number(1))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(view.revision, number(1));
    assert_eq!(ids(&view).len(), 4);
}

#[tokio::test]
async fn the_latest_revision_is_read_by_its_number_too() {
    let (backend, latest) = two_revisions().await;

    let view = find_revision(&latest, &backend, &package(), number(2))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(view.revision, number(2));
    assert_eq!(ids(&view), vec!["acme.orders.v1.Orders/Create"]);
}

#[tokio::test]
async fn a_revision_that_was_never_pushed_or_that_retention_removed_is_not_found() {
    let (backend, latest) = two_revisions().await;
    backend.forget_revision(&package(), number(1));

    for missing in [1, 3] {
        assert!(
            find_revision(&latest, &backend, &package(), number(missing))
                .await
                .unwrap()
                .is_none(),
            "{missing}"
        );
    }
}

#[tokio::test]
async fn a_revision_of_a_package_the_node_does_not_hold_is_not_found() {
    let (backend, latest) = two_revisions().await;

    assert!(
        find_revision(
            &latest,
            &backend,
            &"acme.other.v1".parse().unwrap(),
            number(1)
        )
        .await
        .unwrap()
        .is_none()
    );
}

#[tokio::test]
async fn a_backend_that_cannot_read_a_revision_fails_the_read() {
    let (backend, latest) = two_revisions().await;
    backend.fail(FailingMethod::Revision, 1);

    assert!(
        find_revision(&latest, &backend, &package(), number(1))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_contract_found_by_its_package_carries_the_source_of_its_latest_revision() {
    let (_backend, latest) = two_revisions().await;

    let found = find_contract(&latest, &package()).unwrap();

    let proto = found.proto.expect("the source of the revision is rendered");
    assert!(proto.starts_with("syntax = \"proto3\";\n"), "{proto}");
    assert!(proto.contains("package acme.orders.v1;"), "{proto}");
    assert!(
        proto.contains("  rpc Create(CreateOrder) returns (Order);"),
        "{proto}"
    );
    assert!(!proto.contains("rpc Legacy"), "{proto}");
}

#[tokio::test]
async fn a_revision_found_by_its_number_carries_the_source_of_that_revision() {
    let (backend, latest) = two_revisions().await;

    let older = find_revision(&latest, &backend, &package(), number(1))
        .await
        .unwrap()
        .unwrap();

    let proto = older.proto.expect("the source of the revision is rendered");
    assert!(
        proto.contains("rpc Legacy(CreateOrder) returns (Order)"),
        "{proto}"
    );
    assert!(proto.contains("option deprecated = true;"), "{proto}");
}

#[tokio::test]
async fn a_contract_in_a_listing_carries_no_source() {
    let (_backend, latest) = two_revisions().await;

    let listed = list_contracts(&latest);

    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].proto, None);
}
