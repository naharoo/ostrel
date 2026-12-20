use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::BackendError;
use ostrel_backend::types::{Registration, SessionId};
use ostrel_gateway_proto::identifiers::{OpId, RegId};
use ostrel_values::NodeId;

use super::*;
use crate::test_backend::{FailingMethod, FakeBackend, FakeCall};
use crate::test_support::{CREATE, asking_node, backend_clock};

const SESSION: &str = "session-orders-1";

fn op(text: &str) -> OpId {
    text.parse().unwrap()
}

fn registration(reg_id: RegId) -> Registration {
    Registration {
        reg_id,
        client_id: "orders-app".to_owned(),
        session_id: SessionId::try_from(SESSION).unwrap(),
        node_id: NodeId::generate(),
        group: "blue".parse().unwrap(),
        ops: vec![op(CREATE)],
        capacity: 4,
        labels: BTreeMap::new(),
        lease_ttl: Duration::from_secs(30),
        sdk: None,
    }
}

async fn registered(backend: &FakeBackend) -> (RegId, Registration) {
    let reg_id = RegId::generate();
    let held = registration(reg_id);
    backend.register(held.clone()).await.unwrap();
    backend.take_calls();
    (reg_id, held)
}

fn deregistered(calls: &[FakeCall]) -> Vec<RegId> {
    calls
        .iter()
        .filter_map(|call| {
            if let FakeCall::Deregister { reg_id } = call {
                Some(*reg_id)
            } else {
                None
            }
        })
        .collect()
}

#[tokio::test]
async fn a_live_registration_is_removed_and_the_removed_registration_is_answered() {
    let backend = FakeBackend::new(backend_clock());
    let (reg_id, held) = registered(&backend).await;

    let removed = RegistrationRemovals::new(&backend)
        .remove(reg_id)
        .await
        .expect("the removal is made");

    assert_eq!(removed, Some(held));
    assert_eq!(deregistered(&backend.take_calls()), vec![reg_id]);
    assert_eq!(
        backend.members(&op(CREATE), &asking_node()).await.unwrap(),
        Vec::new()
    );
}

#[tokio::test]
async fn a_registration_nobody_holds_is_not_found_and_nothing_is_deregistered() {
    let backend = FakeBackend::new(backend_clock());
    registered(&backend).await;

    let removed = RegistrationRemovals::new(&backend)
        .remove(RegId::generate())
        .await
        .expect("an unknown registration is an answer, not a failure");

    assert_eq!(removed, None);
    assert_eq!(deregistered(&backend.take_calls()), Vec::new());
}

#[tokio::test]
async fn a_registration_another_operator_removed_between_the_listing_and_the_removal_is_not_found()
{
    let backend = FakeBackend::new(backend_clock());
    let (reg_id, _held) = registered(&backend).await;
    backend.remove_before_the_next_deregister(reg_id);

    let removed = RegistrationRemovals::new(&backend)
        .remove(reg_id)
        .await
        .expect("a removal that found nothing to remove is an answer, not a failure");

    assert_eq!(
        removed, None,
        "the removal that removed nothing says so, as one of an id nobody holds does"
    );
    assert_eq!(
        deregistered(&backend.take_calls()),
        vec![reg_id],
        "the Backend was asked, and answered that it removed nothing"
    );
}

#[tokio::test]
async fn a_registration_whose_lease_ran_out_is_not_found() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (reg_id, _held) = registered(&backend).await;
    clock.advance(Duration::from_secs(31)).unwrap();

    let removed = RegistrationRemovals::new(&backend)
        .remove(reg_id)
        .await
        .unwrap();

    assert_eq!(removed, None);
}

#[tokio::test]
async fn a_registration_on_a_later_page_of_the_listing_is_found() {
    let backend = FakeBackend::new(backend_clock());
    let mut ids = Vec::new();
    for _ in 0..501 {
        ids.push(registered(&backend).await.0);
    }
    ids.sort_by_key(ToString::to_string);
    let last = *ids.last().unwrap();

    let removed = RegistrationRemovals::new(&backend)
        .remove(last)
        .await
        .unwrap();

    assert_eq!(removed.map(|held| held.reg_id), Some(last));
    assert_eq!(deregistered(&backend.take_calls()), vec![last]);
}

#[tokio::test]
async fn a_forced_removal_bars_nothing_so_the_session_may_register_again() {
    let backend = FakeBackend::new(backend_clock());
    let (reg_id, held) = registered(&backend).await;
    RegistrationRemovals::new(&backend)
        .remove(reg_id)
        .await
        .unwrap();

    backend.register(held.clone()).await.unwrap();
    let again = RegistrationRemovals::new(&backend)
        .remove(reg_id)
        .await
        .unwrap();

    assert_eq!(again, Some(held));
}

#[tokio::test]
async fn a_backend_that_did_not_take_the_removal_fails_it_and_the_registration_stays() {
    let backend = FakeBackend::new(backend_clock());
    let (reg_id, _held) = registered(&backend).await;
    backend.fail(FailingMethod::Deregister, 1);

    let error = RegistrationRemovals::new(&backend)
        .remove(reg_id)
        .await
        .expect_err("the Backend did not answer");

    assert!(
        matches!(error, BackendError::NotExecuted { .. }),
        "{error:?}"
    );
    assert_eq!(
        backend
            .members(&op(CREATE), &asking_node())
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn a_backend_that_did_not_answer_the_listing_fails_the_removal_and_deregisters_nothing() {
    let backend = FakeBackend::new(backend_clock());
    let (reg_id, _held) = registered(&backend).await;
    backend.fail(FailingMethod::Registrations, 1);

    let error = RegistrationRemovals::new(&backend)
        .remove(reg_id)
        .await
        .expect_err("the Backend did not answer the listing");

    assert!(
        matches!(error, BackendError::NotExecuted { .. }),
        "{error:?}"
    );
    assert_eq!(deregistered(&backend.take_calls()), Vec::new());
    assert_eq!(
        backend
            .members(&op(CREATE), &asking_node())
            .await
            .unwrap()
            .len(),
        1
    );
}
