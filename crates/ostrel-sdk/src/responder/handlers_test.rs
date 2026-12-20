use ostrel_gateway_proto::canonical_descriptor_set::ContentHash;
use ostrel_gateway_proto::identifiers::OpId;

use super::*;
use crate::responder::test_support::{
    CONTENT_HASH, CREATE, DESCRIPTOR_SET, TRACK, built, details, echoing, handler,
};

const OTHER_HASH: &str = "sha256:0000000000000000000000000000000000000000000000000000000000000000";

fn op(text: &str) -> OpId {
    text.parse().expect("the test's own op id")
}

fn ops(handlers: &Handlers) -> Vec<String> {
    handlers.ops().map(ToString::to_string).collect()
}

#[test]
fn a_handler_names_the_op_it_serves() {
    let handler = echoing(CREATE);

    assert_eq!(handler.op(), &op(CREATE));
}

#[test]
fn a_handler_of_an_op_id_names_the_op_it_serves_and_cannot_be_refused() {
    let handler = Handler::for_op(op(CREATE), |_ctx, _payload| {
        Box::pin(async { Handled::Response(Vec::new()) })
    });

    assert_eq!(handler.op(), &op(CREATE));
}

#[test]
fn handlers_made_of_a_content_hash_serve_the_ops_they_were_made_of() {
    let hash = CONTENT_HASH
        .parse::<ContentHash>()
        .expect("the test's own content hash");

    let handlers = Handlers::for_contract(
        DESCRIPTOR_SET,
        hash.clone(),
        vec![echoing(TRACK), echoing(CREATE)],
    )
    .expect("two handlers of two ops form a contract");

    assert_eq!(ops(&handlers), [CREATE, TRACK]);
    assert_eq!(handlers.content_hash(), &hash);
    assert_eq!(handlers.descriptor_set(), DESCRIPTOR_SET);
}

#[test]
fn handlers_made_of_a_content_hash_refuse_nothing_to_serve_and_an_op_handled_twice() {
    let hash = CONTENT_HASH
        .parse::<ContentHash>()
        .expect("the test's own content hash");

    let none = Handlers::for_contract(DESCRIPTOR_SET, hash.clone(), Vec::new())
        .expect_err("no handler serves nothing");
    let twice =
        Handlers::for_contract(DESCRIPTOR_SET, hash, vec![echoing(CREATE), echoing(CREATE)])
            .expect_err("one op has one handler");

    assert_eq!(none, HandlersError::NoHandlers);
    assert_eq!(twice, HandlersError::OpHandledTwice { op: op(CREATE) });
}

#[test]
fn a_handler_of_text_that_is_no_op_id_is_refused() {
    let error = Handler::of("not an op", |_ctx, _payload| {
        Box::pin(async { Handled::Response(Vec::new()) })
    })
    .expect_err("text that is no op id names no op");

    assert_eq!(
        error,
        HandlersError::OpUnreadable {
            op: "not an op".to_owned(),
            source: "not an op"
                .parse::<OpId>()
                .expect_err("the test's own unreadable op"),
        }
    );
    assert_eq!(
        error.to_string(),
        format!(
            "`not an op` is no op id: {}",
            "not an op"
                .parse::<OpId>()
                .expect_err("the test's own unreadable op")
        )
    );
}

#[tokio::test]
async fn a_handler_runs_the_function_it_was_made_of() {
    let handler = handler(CREATE, |ctx, payload| async move {
        let mut answer = ctx.call_id().to_string().into_bytes();
        answer.extend(payload);
        Handled::Response(answer)
    });

    let answered = handler
        .call(built(details()).ctx, Start::Unary(b"!".to_vec()))
        .await;

    assert_eq!(
        answered,
        Handled::Response(format!("{}!", crate::responder::test_support::CALL).into_bytes())
    );
}

#[test]
fn handlers_of_one_contract_serve_the_ops_they_were_made_of_in_op_id_order() {
    let handlers = Handlers::new(
        DESCRIPTOR_SET,
        CONTENT_HASH,
        vec![echoing(TRACK), echoing(CREATE)],
    )
    .expect("two handlers of one contract");

    assert_eq!(ops(&handlers), [CREATE, TRACK]);
    assert_eq!(handlers.descriptor_set(), DESCRIPTOR_SET);
    assert_eq!(handlers.content_hash().as_str(), CONTENT_HASH);
    assert!(handlers.handler(&op(TRACK)).is_some());
    assert!(
        handlers
            .handler(&op("acme.orders.v1.Orders/Cancel"))
            .is_none()
    );
}

#[test]
fn handlers_that_serve_nothing_are_refused() {
    let error = Handlers::new(DESCRIPTOR_SET, CONTENT_HASH, Vec::new())
        .expect_err("a contract with no handler serves nothing");

    assert_eq!(error, HandlersError::NoHandlers);
    assert_eq!(error.to_string(), "no handler is given to serve");
}

#[test]
fn two_handlers_of_one_op_are_refused() {
    let error = Handlers::new(
        DESCRIPTOR_SET,
        CONTENT_HASH,
        vec![echoing(CREATE), echoing(CREATE)],
    )
    .expect_err("one op has one handler");

    assert_eq!(error, HandlersError::OpHandledTwice { op: op(CREATE) });
    assert_eq!(
        error.to_string(),
        "the op `acme.orders.v1.Orders/Create` has two handlers"
    );
}

#[test]
fn a_content_hash_that_is_no_hash_is_refused() {
    let error = Handlers::new(DESCRIPTOR_SET, "sha256:short", vec![echoing(CREATE)])
        .expect_err("the hash identifies the contract");

    assert_eq!(
        error,
        HandlersError::ContentHashUnreadable {
            source: "sha256:short"
                .parse::<ContentHash>()
                .expect_err("the test's own unreadable hash"),
        }
    );
    assert_eq!(
        error.to_string(),
        format!(
            "the content hash of the contract is unreadable: {}",
            "sha256:short"
                .parse::<ContentHash>()
                .expect_err("the test's own unreadable hash")
        )
    );
}

#[test]
fn the_handlers_of_two_services_of_one_contract_are_served_together() {
    let orders = Handlers::new(DESCRIPTOR_SET, CONTENT_HASH, vec![echoing(CREATE)])
        .expect("the handlers of one service");
    let tracking = Handlers::new(DESCRIPTOR_SET, CONTENT_HASH, vec![echoing(TRACK)])
        .expect("the handlers of another service");

    let together = orders.and(tracking).expect("one contract");

    assert_eq!(ops(&together), [CREATE, TRACK]);
}

#[test]
fn the_handlers_of_two_contracts_are_not_served_together() {
    let orders = Handlers::new(DESCRIPTOR_SET, CONTENT_HASH, vec![echoing(CREATE)])
        .expect("the handlers of one contract");
    let other = Handlers::new(DESCRIPTOR_SET, OTHER_HASH, vec![echoing(TRACK)])
        .expect("the handlers of another contract");

    let error = orders
        .and(other)
        .expect_err("a registration serves the ops of one contract");

    assert_eq!(
        error,
        HandlersError::DifferentContracts {
            ours: CONTENT_HASH.parse().expect("a hash"),
            theirs: OTHER_HASH.parse().expect("a hash"),
        }
    );
    assert_eq!(
        error.to_string(),
        format!("the handlers belong to two contracts, `{CONTENT_HASH}` and `{OTHER_HASH}`")
    );
}

#[test]
fn the_same_op_handled_in_two_handlers_is_refused_when_they_are_served_together() {
    let first = Handlers::new(DESCRIPTOR_SET, CONTENT_HASH, vec![echoing(CREATE)])
        .expect("the handlers of one service");
    let second = Handlers::new(DESCRIPTOR_SET, CONTENT_HASH, vec![echoing(CREATE)])
        .expect("the handlers of another service");

    let error = first.and(second).expect_err("one op has one handler");

    assert_eq!(error, HandlersError::OpHandledTwice { op: op(CREATE) });
}

#[test]
fn a_declared_reply_is_not_retryable_and_says_nothing_until_the_handler_says_so() {
    let reply = DeclaredReply::new("acme.orders.v1.InsufficientStock", b"stock".to_vec());

    assert_eq!(reply.type_name(), "acme.orders.v1.InsufficientStock");
    assert_eq!(reply.payload(), b"stock");
    assert!(!reply.is_retryable());
    assert_eq!(reply.message(), "");
}

#[test]
fn a_declared_reply_a_handler_marked_retryable_and_worded_is_both() {
    let reply = DeclaredReply::new("acme.orders.v1.InsufficientStock", b"stock".to_vec())
        .retryable()
        .with_message("counting".to_owned());

    assert!(reply.is_retryable());
    assert_eq!(reply.message(), "counting");
}

#[test]
fn a_handler_prints_the_op_it_serves_and_nothing_of_the_function_it_runs() {
    let handler = echoing(CREATE);

    assert_eq!(
        format!("{handler:?}"),
        format!("Handler {{ op: {:?}, .. }}", op(CREATE))
    );
}
