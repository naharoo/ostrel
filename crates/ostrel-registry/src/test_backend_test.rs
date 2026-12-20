use std::num::NonZeroU32;

use ostrel_backend::Backend;
use ostrel_backend::types::{Page, RegFilter};
use ostrel_gateway_proto::identifiers::OpId;

use super::FakeBackend;

fn op() -> OpId {
    "acme.orders.v1.Orders/Cancel".parse().unwrap()
}

fn of_the_op() -> RegFilter {
    RegFilter {
        op: Some(op()),
        ..RegFilter::default()
    }
}

fn page(limit: u32) -> Page {
    Page {
        after: None,
        limit: NonZeroU32::new(limit).unwrap(),
    }
}

#[tokio::test]
async fn a_registration_whose_lease_has_ended_is_not_listed() {
    let backend = FakeBackend::new();
    backend.add_lapsed_member(&op(), "eu");

    let listed = backend.registrations(of_the_op(), page(10)).await.unwrap();

    assert_eq!(listed.items, []);
    assert_eq!(listed.next, None);
}

#[tokio::test]
async fn a_live_registration_is_listed() {
    let backend = FakeBackend::new();
    backend.add_member(&op(), "eu");
    backend.add_lapsed_member(&op(), "us");

    let listed = backend.registrations(of_the_op(), page(10)).await.unwrap();

    assert_eq!(
        listed
            .items
            .iter()
            .map(|info| info.registration.group.to_string())
            .collect::<Vec<_>>(),
        ["eu"]
    );
}

#[tokio::test]
async fn a_page_holds_no_more_than_its_limit_and_says_there_is_more() {
    let backend = FakeBackend::new();
    backend.add_member(&op(), "eu");
    backend.add_member(&op(), "us");

    let first = backend.registrations(of_the_op(), page(1)).await.unwrap();
    let all = backend.registrations(of_the_op(), page(2)).await.unwrap();

    assert_eq!((first.items.len(), first.next.is_some()), (1, true));
    assert_eq!((all.items.len(), all.next), (2, None));
}

#[tokio::test]
async fn every_listing_is_recorded_with_its_filter_and_page() {
    let backend = FakeBackend::new();

    backend.registrations(of_the_op(), page(1)).await.unwrap();

    assert_eq!(backend.registrations_queries(), [(of_the_op(), page(1))]);
}
