use std::convert::Infallible;

use super::*;
use crate::responder::ctx::Cancelled;
use crate::responder::handlers::DeclaredReply;

#[derive(Debug, Clone, PartialEq, Eq)]
struct OutOfStock(&'static str);

impl From<OutOfStock> for HandlerError<OutOfStock> {
    fn from(error: OutOfStock) -> Self {
        Self::declared(error)
    }
}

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

#[derive(Debug, thiserror::Error)]
#[error("could not save the order")]
struct SaveFailed(#[source] std::io::Error);

fn refused_connection() -> std::io::Error {
    std::io::Error::from(std::io::ErrorKind::ConnectionRefused)
}

#[test]
fn an_error_the_op_does_not_declare_is_reported_undeclared_with_its_chain_for_the_responder_s_log()
{
    let error: HandlerError<OutOfStock> =
        HandlerError::undeclared(SaveFailed(refused_connection()));

    assert_eq!(
        error.into_handled(never_called),
        Handled::Undeclared {
            description: "could not save the order: connection refused".to_owned()
        }
    );
}

#[test]
fn an_undeclared_error_stays_undeclared_whatever_is_said_about_retrying_or_a_message() {
    let error: HandlerError<OutOfStock> = HandlerError::undeclared(refused_connection())
        .retryable()
        .with_message("ignored".to_owned());

    assert_eq!(
        error.into_handled(never_called),
        Handled::Undeclared {
            description: "connection refused".to_owned()
        }
    );
}

#[test]
fn an_op_that_declares_no_error_can_still_report_an_undeclared_one() {
    let error: HandlerError<Infallible> = HandlerError::undeclared(refused_connection());

    assert_eq!(
        error.into_handled(|never| match *never {}),
        Handled::Undeclared {
            description: "connection refused".to_owned()
        }
    );
}

#[test]
fn an_undeclared_error_is_not_equal_to_a_declared_one_or_a_cancellation() {
    let undeclared: HandlerError<OutOfStock> = HandlerError::undeclared(refused_connection());
    let declared: HandlerError<OutOfStock> = OutOfStock("sku-1").into();

    assert_ne!(undeclared, declared);
    assert_ne!(undeclared, HandlerError::cancelled());
}

fn saved(result: Result<u8, SaveFailed>) -> Result<u8, HandlerError<OutOfStock>> {
    let order = result?;
    Ok(order + 1)
}

#[test]
fn a_failed_call_of_the_handlers_own_work_ends_the_handler_with_an_undeclared_error_through_the_question_mark()
 {
    assert_eq!(saved(Ok(1)), Ok(2));
    assert_eq!(
        saved(Err(SaveFailed(refused_connection())))
            .expect_err("the save failed")
            .into_handled(never_called),
        Handled::Undeclared {
            description: "could not save the order: connection refused".to_owned()
        }
    );
}

fn read(result: Result<u8, std::io::Error>) -> Result<u8, HandlerError<Infallible>> {
    Ok(result?)
}

#[test]
fn the_question_mark_reports_an_error_of_the_standard_library_undeclared_for_an_op_that_declares_none()
 {
    assert_eq!(
        read(Err(refused_connection()))
            .expect_err("the read failed")
            .into_handled(|never| match *never {}),
        Handled::Undeclared {
            description: "connection refused".to_owned()
        }
    );
}

fn declared(result: Result<u8, OutOfStock>) -> Result<u8, HandlerError<OutOfStock>> {
    Ok(result?)
}

#[test]
fn the_question_mark_on_a_value_of_the_declared_union_keeps_it_declared() {
    assert_eq!(
        declared(Err(OutOfStock("sku-1")))
            .expect_err("the shelf is empty")
            .into_handled(reply_of),
        Handled::Declared(DeclaredReply::new(
            "acme.orders.v1.InsufficientStock",
            b"sku-1".to_vec()
        ))
    );
}

#[test]
fn a_cancellation_that_is_the_error_of_a_question_mark_is_an_undeclared_error_and_not_a_stop() {
    fn stopped(result: Result<u8, Cancelled>) -> Result<u8, HandlerError<OutOfStock>> {
        Ok(result?)
    }

    assert_eq!(
        stopped(Err(Cancelled::Gone))
            .expect_err("the attempt is gone")
            .into_handled(never_called),
        Handled::Undeclared {
            description: "the attempt has ended on the node".to_owned()
        }
    );
}
