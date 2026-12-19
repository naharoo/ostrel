use crate::test_support::asking_node;
use std::num::NonZeroU32;

use ostrel_backend::types::{Cursor, GroupInfo, Page};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

use super::*;
use crate::test_backend::{FailingMethod, FakeBackend, FakeCall};
use crate::test_support::{ORDERS_CONTRACT, backend_clock, op, orders_revision, synced_revisions};

fn page(after: Option<&str>, limit: u32) -> Page {
    Page {
        after: after.map(|key| Cursor::try_from(key).unwrap()),
        limit: NonZeroU32::new(limit).unwrap(),
    }
}

async fn orders() -> (FakeBackend, LatestRevisions) {
    let backend = FakeBackend::new(backend_clock());
    backend.store_revision(orders_revision(ORDERS_CONTRACT, 1));
    let latest =
        Arc::into_inner(synced_revisions(&backend).await).expect("the test holds the only handle");
    (backend, latest)
}

fn ids(paged: &Paged<OpView>) -> Vec<String> {
    paged.items.iter().map(|view| view.id.to_string()).collect()
}

fn group(name: &str, live: u32) -> GroupInfo {
    GroupInfo {
        group: name.parse().unwrap(),
        live_registrations: live,
        advertised_credits: 5,
        running_attempts: 2,
        local_registrations: 0,
        local_credits: 0,
    }
}

#[tokio::test]
async fn every_op_of_the_latest_revisions_is_listed_in_id_order_with_its_pattern_and_policy() {
    let (backend, latest) = orders().await;

    let all = list_ops(&latest, &backend, &asking_node(), &page(None, 500))
        .await
        .unwrap();

    let listed = ids(&all);
    let mut sorted = listed.clone();
    sorted.sort();
    assert_eq!(listed, sorted);
    assert!(listed.contains(&"acme.orders.v1.Orders/Create".to_owned()));
    assert_eq!(all.next, None);
    let create = all
        .items
        .iter()
        .find(|view| view.id == op("acme.orders.v1.Orders/Create"))
        .unwrap();
    assert_eq!(create.contract.to_string(), "acme.orders.v1");
    assert_eq!(create.revision.get(), 1);
    assert_eq!(create.pattern, ExchangePattern::RequestResponse);
    assert_eq!(create.invalid_reasons, Vec::<String>::new());
    assert!(create.policy.is_some());
    let watch = all
        .items
        .iter()
        .find(|view| view.id == op("acme.orders.v1.Orders/Watch"))
        .unwrap();
    assert_eq!(watch.pattern, ExchangePattern::RequestStream);
    let legacy = all
        .items
        .iter()
        .find(|view| view.id == op("acme.orders.v1.Orders/Legacy"))
        .unwrap();
    assert!(legacy.deprecated);
}

#[tokio::test]
async fn a_page_of_ops_asks_the_backend_for_the_members_of_its_own_ops_alone() {
    let (backend, latest) = orders().await;
    let first = list_ops(&latest, &backend, &asking_node(), &page(None, 500))
        .await
        .unwrap();
    let wanted = ids(&first);
    backend.take_calls();

    let paged = list_ops(&latest, &backend, &asking_node(), &page(None, 2))
        .await
        .unwrap();

    assert_eq!(ids(&paged), wanted[..2]);
    assert_eq!(
        paged.next.map(|cursor| cursor.to_string()),
        Some(wanted[1].clone())
    );
    let asked: Vec<String> = backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::Members { op, .. } = call {
                Some(op.to_string())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(asked, wanted[..2]);
}

#[tokio::test]
async fn the_page_after_a_cursor_starts_at_the_next_op_even_if_that_op_is_gone() {
    let (backend, latest) = orders().await;
    let all = ids(
        &list_ops(&latest, &backend, &asking_node(), &page(None, 500))
            .await
            .unwrap(),
    );

    let after = list_ops(&latest, &backend, &asking_node(), &page(Some(&all[1]), 2))
        .await
        .unwrap();

    assert_eq!(ids(&after), all[2..4]);
}

#[tokio::test]
async fn an_op_shows_the_groups_serving_it_now() {
    let (backend, latest) = orders().await;
    let create = op("acme.orders.v1.Orders/Create");
    backend.set_members(&create, vec![group("billing", 2)]);

    let view = find_op(&latest, &backend, &asking_node(), &create)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(view.groups, vec![group("billing", 2)]);
}

#[tokio::test]
async fn an_op_no_revision_declares_is_not_found() {
    let (backend, latest) = orders().await;

    let found = find_op(
        &latest,
        &backend,
        &asking_node(),
        &op("acme.orders.v1.Orders/Nope"),
    )
    .await
    .unwrap();

    assert!(found.is_none());
}

#[tokio::test]
async fn a_backend_that_cannot_list_members_fails_the_read() {
    let (backend, latest) = orders().await;
    backend.fail(FailingMethod::Members, 1);

    let found = find_op(
        &latest,
        &backend,
        &asking_node(),
        &op("acme.orders.v1.Orders/Create"),
    )
    .await;

    assert!(matches!(found, Err(BackendError::NotExecuted { .. })));
}
