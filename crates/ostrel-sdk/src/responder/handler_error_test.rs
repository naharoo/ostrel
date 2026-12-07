use std::convert::Infallible;

use super::*;
use crate::responder::handlers::DeclaredReply;

#[derive(Debug, Clone, PartialEq, Eq)]
struct OutOfStock(&'static str);

fn reply_of(error: &OutOfStock) -> DeclaredReply {
    DeclaredReply::new(
        "acme.orders.v1.InsufficientStock",
        error.0.as_bytes().to_vec(),
    )
}

fn never_called(_error: &OutOfStock) -> DeclaredReply {
    unreachable!("a cancellation has no declared error to encode")
}

#[test]
fn a_declared_error_is_not_retryable_and_has_no_message_unless_the_handler_says_so() {
    let error = HandlerError::from(OutOfStock("sku-1"));

    assert_eq!(
        error.into_handled(reply_of),
        Handled::Declared(DeclaredReply::new(
            "acme.orders.v1.InsufficientStock",
            b"sku-1".to_vec()
        ))
    );
}

#[test]
fn a_retryable_declared_error_is_reported_retryable_with_no_message() {
    let error = HandlerError::from(OutOfStock("sku-1")).retryable();

    assert_eq!(
        error.into_handled(reply_of),
        Handled::Declared(
            DeclaredReply::new("acme.orders.v1.InsufficientStock", b"sku-1".to_vec()).retryable()
        )
    );
}

#[test]
fn a_declared_error_with_a_message_is_reported_with_it_and_stays_not_retryable() {
    let error =
        HandlerError::from(OutOfStock("sku-1")).with_message("the shelf is empty".to_owned());

    assert_eq!(
        error.into_handled(reply_of),
        Handled::Declared(
            DeclaredReply::new("acme.orders.v1.InsufficientStock", b"sku-1".to_vec())
                .with_message("the shelf is empty".to_owned())
        )
    );
}

#[test]
fn a_declared_error_may_be_retryable_and_carry_a_message_in_either_order() {
    let expected = Handled::Declared(
        DeclaredReply::new("acme.orders.v1.InsufficientStock", b"sku-1".to_vec())
            .retryable()
            .with_message("recount".to_owned()),
    );

    let one = HandlerError::from(OutOfStock("sku-1"))
        .retryable()
        .with_message("recount".to_owned());
    let other = HandlerError::from(OutOfStock("sku-1"))
        .with_message("recount".to_owned())
        .retryable();

    assert_eq!(one.into_handled(reply_of), expected);
    assert_eq!(other.into_handled(reply_of), expected);
}

#[test]
fn a_cancellation_is_reported_cancelled_without_asking_for_an_encoding() {
    let error: HandlerError<OutOfStock> = HandlerError::cancelled();

    assert_eq!(error.into_handled(never_called), Handled::Cancelled);
}

#[test]
fn a_cancellation_stays_a_cancellation_whatever_is_said_about_retrying_or_a_message() {
    let error: HandlerError<OutOfStock> = HandlerError::cancelled()
        .retryable()
        .with_message("ignored".to_owned());

    assert_eq!(error.into_handled(never_called), Handled::Cancelled);
}

#[test]
fn an_op_that_declares_no_error_can_still_report_its_cancellation() {
    let error: HandlerError<Infallible> = HandlerError::cancelled();

    assert_eq!(
        error.into_handled(|never| match *never {}),
        Handled::Cancelled
    );
}

#[test]
fn a_cancellation_is_not_equal_to_a_declared_error() {
    let declared: HandlerError<OutOfStock> = OutOfStock("sku-1").into();

    assert_ne!(declared, HandlerError::cancelled());
}
