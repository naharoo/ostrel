use ostrel_backend::types::RevisionNumber;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::AppError;
use prost::Message as _;
use prost_reflect::{DescriptorPool, DynamicMessage, Value};

use super::*;
use crate::test_backend::FailingMethod;
use crate::test_support::{CREATE, CallFixture, ORDERS_CONTRACT, op, orders_revision};

/// The contract as its latest revision has it: `Order` has no `legacy` field and `Create` is not deprecated.
fn the_latest_contract() -> String {
    ORDERS_CONTRACT
        .replace(
            "rpc Create(CreateOrder) returns (Order);",
            "rpc Create(CreateOrder) returns (Order) { option (ostrel.op) = { errors: [\"acme.orders.v1.OutOfStock\"] }; }",
        )
        .replace(
            "message Order {",
            "message OutOfStock { string sku = 1; }\nmessage Order {",
        )
}

/// Revision 1 of the contract: `Order` still has the field `legacy`, and `Create` is deprecated.
fn the_contract_the_call_ran_under() -> String {
    the_latest_contract()
        .replace(
            "message Order { string id = 1; }",
            "message Order { string id = 1; string legacy = 2; }",
        )
        .replace(
            "returns (Order) { option (ostrel.op)",
            "returns (Order) { option deprecated = true; option (ostrel.op)",
        )
}

/// A node whose call ran under revision 1 and whose latest revision is 2.
async fn node_of_two_revisions() -> CallFixture {
    let fixture = CallFixture::admitted_under(&the_contract_the_call_ran_under()).await;
    fixture
        .backend
        .store_revision(orders_revision(&the_latest_contract(), 2));
    fixture
        .latest
        .sync(&fixture.backend)
        .await
        .expect("the fake Backend lists contracts");
    fixture
}

fn order_of_revision_one(id: &str, legacy: &str) -> Vec<u8> {
    let revision = orders_revision(&the_contract_the_call_ran_under(), 1);
    let pool = DescriptorPool::decode(revision.descriptor_set.as_ref()).expect("a descriptor set");
    let message = pool
        .get_message_by_name("acme.orders.v1.Order")
        .expect("Order is declared");
    let mut order = DynamicMessage::new(message);
    order.set_field_by_name("id", Value::String(id.to_owned()));
    order.set_field_by_name("legacy", Value::String(legacy.to_owned()));
    order.encode_to_vec()
}

fn out_of_stock(sku: &str) -> AppError {
    let revision = orders_revision(&the_latest_contract(), 2);
    let pool = DescriptorPool::decode(revision.descriptor_set.as_ref()).expect("a descriptor set");
    let message = pool
        .get_message_by_name("acme.orders.v1.OutOfStock")
        .expect("OutOfStock is declared");
    let mut error = DynamicMessage::new(message);
    error.set_field_by_name("sku", Value::String(sku.to_owned()));
    AppError {
        r#type: "acme.orders.v1.OutOfStock".to_owned(),
        payload: error.encode_to_vec(),
        retryable: false,
        message: "no stock".to_owned(),
    }
}

fn json(bytes: &[u8]) -> serde_json::Value {
    serde_json::from_slice(bytes).expect("the result is JSON")
}

#[tokio::test]
async fn a_result_is_decoded_with_the_revision_its_call_ran_under_and_not_the_latest() {
    let node = node_of_two_revisions().await;
    let revisions = CallRevisions::new(&node.backend, &node.latest);

    let revision = revisions
        .of_call(node.call_id)
        .await
        .expect("the call's revision is held");
    let decoded = revision
        .result_json(&order_of_revision_one("o-1", "kept"))
        .expect("the result decodes");

    assert_eq!(
        json(&decoded),
        serde_json::json!({"id": "o-1", "legacy": "kept"})
    );
}

#[tokio::test]
async fn a_result_of_a_call_admitted_under_the_latest_revision_is_decoded_with_it() {
    let node = node_of_two_revisions().await;
    let revisions = CallRevisions::new(&node.backend, &node.latest);

    let revision = revisions
        .of_op(&op(CREATE), 2)
        .await
        .expect("the latest revision is held");
    let decoded = revision
        .result_json(&order_of_revision_one("o-1", "dropped"))
        .expect("the result decodes");

    assert_eq!(json(&decoded), serde_json::json!({"id": "o-1"}));
}

#[tokio::test]
async fn a_call_is_deprecated_as_the_revision_it_ran_under_says() {
    let node = node_of_two_revisions().await;
    let revisions = CallRevisions::new(&node.backend, &node.latest);

    let ran_under = revisions.of_call(node.call_id).await.expect("held");
    let latest = revisions.of_op(&op(CREATE), 2).await.expect("held");

    assert_eq!((ran_under.deprecated(), latest.deprecated()), (true, false));
}

#[tokio::test]
async fn a_declared_error_is_decoded_as_its_message_type_in_the_revision_of_the_call() {
    let node = node_of_two_revisions().await;
    let revisions = CallRevisions::new(&node.backend, &node.latest);
    let revision = revisions.of_call(node.call_id).await.expect("held");

    let decoded = revision
        .declared_error_json(&out_of_stock("A-1"))
        .expect("a declared error decodes");

    assert_eq!(json(&decoded), serde_json::json!({"sku": "A-1"}));
}

#[tokio::test]
async fn an_error_type_the_revision_does_not_have_is_refused_by_its_name() {
    let node = node_of_two_revisions().await;
    let revisions = CallRevisions::new(&node.backend, &node.latest);
    let revision = revisions.of_call(node.call_id).await.expect("held");
    let mut error = out_of_stock("A-1");
    "acme.orders.v1.Nothing".clone_into(&mut error.r#type);

    let refused = revision
        .declared_error_json(&error)
        .expect_err("the type is not in the revision");

    assert_eq!(
        refused,
        TellingRefused::UnknownErrorType("acme.orders.v1.Nothing".to_owned())
    );
}

#[tokio::test]
async fn bytes_that_are_not_the_message_are_refused() {
    let node = node_of_two_revisions().await;
    let revisions = CallRevisions::new(&node.backend, &node.latest);
    let revision = revisions.of_call(node.call_id).await.expect("held");

    let refused = revision
        .result_json(&[0xff, 0xff, 0xff])
        .expect_err("the bytes are not a message");

    assert!(
        matches!(refused, TellingRefused::Undecodable(_)),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_call_the_backend_does_not_hold_has_no_revision() {
    let node = node_of_two_revisions().await;
    let revisions = CallRevisions::new(&node.backend, &node.latest);

    let unread = revisions
        .of_call(CallId::generate())
        .await
        .expect_err("no such call");

    assert!(matches!(unread, RevisionUnread::NoSuchCall), "{unread:?}");
}

#[tokio::test]
async fn a_backend_that_cannot_read_the_call_says_so_and_is_not_taken_for_a_missing_call() {
    let node = node_of_two_revisions().await;
    let revisions = CallRevisions::new(&node.backend, &node.latest);
    node.backend.fail(FailingMethod::Call, 1);

    let unread = revisions
        .of_call(node.call_id)
        .await
        .expect_err("the Backend failed");

    assert!(matches!(unread, RevisionUnread::Backend(_)), "{unread:?}");
}

#[tokio::test]
async fn a_revision_the_backend_no_longer_holds_is_unreadable_and_never_replaced_by_the_latest() {
    let node = node_of_two_revisions().await;
    let revisions = CallRevisions::new(&node.backend, &node.latest);
    node.backend.forget_revision(
        &"acme.orders.v1".parse().expect("a package"),
        RevisionNumber::try_from(1).expect("a revision number"),
    );

    let unread = revisions
        .of_call(node.call_id)
        .await
        .expect_err("the revision is gone");

    assert!(
        matches!(unread, RevisionUnread::Unreadable { revision: 1, .. }),
        "{unread:?}"
    );
}

#[tokio::test]
async fn a_telling_made_of_the_revision_of_a_call_tells_as_that_revision_does() {
    let node = node_of_two_revisions().await;
    let revisions = CallRevisions::new(&node.backend, &node.latest);
    let revision = revisions
        .of_call(node.call_id)
        .await
        .expect("the call's revision is held");

    let telling = CallTelling::from(revision);

    assert!(telling.deprecated());
    assert_eq!(
        json(
            &telling
                .result_json(&order_of_revision_one("o-1", "kept"))
                .expect("the result decodes")
        ),
        serde_json::json!({"id": "o-1", "legacy": "kept"})
    );
    assert_eq!(
        json(
            &telling
                .declared_error_json(&out_of_stock("sku-1"))
                .expect("the error decodes")
        ),
        serde_json::json!({"sku": "sku-1"})
    );
    assert_eq!(
        telling
            .declared_error_json(&AppError {
                r#type: "acme.orders.v1.Nope".to_owned(),
                ..AppError::default()
            })
            .expect_err("the type is not declared"),
        TellingRefused::UnknownErrorType("acme.orders.v1.Nope".to_owned())
    );
}

#[test]
fn a_telling_made_of_two_functions_tells_as_they_do() {
    let telling = CallTelling::new(
        false,
        |payload| Ok(payload.to_vec()),
        |error| Ok(error.payload.clone()),
    );

    assert!(!telling.deprecated());
    assert_eq!(telling.result_json(b"{}").expect("told"), b"{}".to_vec());
    assert_eq!(
        telling
            .declared_error_json(&AppError {
                payload: b"{\"a\":1}".to_vec(),
                ..AppError::default()
            })
            .expect("told"),
        b"{\"a\":1}".to_vec()
    );
}

#[tokio::test]
async fn revision_zero_is_unreadable() {
    let node = node_of_two_revisions().await;
    let revisions = CallRevisions::new(&node.backend, &node.latest);

    let unread = revisions
        .of_op(&op(CREATE), 0)
        .await
        .expect_err("there is no revision 0");

    assert!(
        matches!(&unread, RevisionUnread::Unreadable { op: unread_op, revision: 0 } if *unread_op == op(CREATE)),
        "{unread:?}"
    );
}

#[tokio::test]
async fn a_contract_the_node_does_not_hold_is_unreadable() {
    let node = node_of_two_revisions().await;
    let revisions = CallRevisions::new(&node.backend, &node.latest);
    let elsewhere = op("acme.shipping.v1.Parcels/Send");

    let unread = revisions
        .of_op(&elsewhere, 1)
        .await
        .expect_err("no contract of that package is held");

    assert!(
        matches!(&unread, RevisionUnread::Unreadable { op: unread_op, revision: 1 } if *unread_op == elsewhere),
        "{unread:?}"
    );
}

#[tokio::test]
async fn an_op_the_revision_does_not_declare_is_unreadable_and_never_read_in_another_revision() {
    let node = node_of_two_revisions().await;
    let revisions = CallRevisions::new(&node.backend, &node.latest);
    let absent = op("acme.orders.v1.Orders/Missing");

    let unread = revisions
        .of_op(&absent, 1)
        .await
        .expect_err("revision 1 has no such op");

    assert!(
        matches!(&unread, RevisionUnread::Unreadable { op: unread_op, revision: 1 } if *unread_op == absent),
        "{unread:?}"
    );
}

#[tokio::test]
async fn an_op_that_is_not_valid_in_its_revision_is_told_by_the_method_the_revision_declares_for_it()
 {
    let node = node_of_two_revisions().await;
    let revisions = CallRevisions::new(&node.backend, &node.latest);
    let garbled = op("acme.orders.v1.Orders/Garbled");

    let revision = revisions.of_op(&garbled, 1).await.expect(
        "the options of Garbled do not read into a policy, but its method is in the revision",
    );
    let decoded = revision
        .result_json(&order_of_revision_one("o-9", "kept"))
        .expect("the result decodes by the response type of the method");

    assert_eq!(
        json(&decoded),
        serde_json::json!({"id": "o-9", "legacy": "kept"}),
        "told by the revision the call ran under, as for a valid op"
    );
    revisions
        .of_op(&op(CREATE), 1)
        .await
        .expect("a valid op of the same revision is read");
}

#[tokio::test]
async fn a_record_that_names_no_op_is_a_bad_record() {
    let node = node_of_two_revisions().await;
    let revisions = CallRevisions::new(&node.backend, &node.latest);
    let mut record = node
        .backend
        .call(&node.call_id)
        .await
        .expect("the fake answers")
        .expect("the call exists");
    record.init.op_id = "not an op".to_owned();
    node.backend.set_record(node.call_id, record);

    let unread = revisions
        .of_call(node.call_id)
        .await
        .expect_err("the record names no op");

    assert!(
        matches!(&unread, RevisionUnread::BadRecord(detail) if detail == "op not an op"),
        "{unread:?}"
    );
}
