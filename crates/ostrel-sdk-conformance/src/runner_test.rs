use h2::Reason;

use super::ended;
use crate::node::ClientEnd;

fn reset(reason: Reason) -> ClientEnd {
    ClientEnd::Reset {
        reason: Some(reason),
        after_half_close: false,
    }
}

fn reset_after_a_half_close(reason: Reason) -> ClientEnd {
    ClientEnd::Reset {
        reason: Some(reason),
        after_half_close: true,
    }
}

#[test]
fn a_bare_reset_is_the_reset_a_step_asked_for_by_code_and_without_one() {
    assert_eq!(ended(&reset(Reason::CANCEL), "reset"), Ok(()));
    assert_eq!(ended(&reset(Reason::CANCEL), "reset:CANCEL"), Ok(()));
}

#[test]
fn a_reset_whose_code_is_not_the_one_asked_for_names_both() {
    assert_eq!(
        ended(&reset(Reason::REFUSED_STREAM), "reset:CANCEL"),
        Err("the client reset with REFUSED_STREAM, expected CANCEL".to_owned())
    );
}

#[test]
fn a_reset_without_a_reason_is_a_reset_of_no_particular_code_and_no_other() {
    let unknown = ClientEnd::Reset {
        reason: None,
        after_half_close: false,
    };
    assert_eq!(ended(&unknown, "reset"), Ok(()));
    assert_eq!(
        ended(&unknown, "reset:CANCEL"),
        Err("the client reset with none, expected CANCEL".to_owned())
    );
}

#[test]
fn a_reset_the_client_sent_after_half_closing_fails_the_step_that_asked_for_a_reset() {
    let failed = Err("the client half-closed, then reset (CANCEL)".to_owned());
    assert_eq!(
        ended(&reset_after_a_half_close(Reason::CANCEL), "reset"),
        failed
    );
    assert_eq!(
        ended(&reset_after_a_half_close(Reason::CANCEL), "reset:CANCEL"),
        failed
    );
}

#[test]
fn a_half_close_is_the_end_a_step_asked_for() {
    assert_eq!(ended(&ClientEnd::HalfClose, "half_close"), Ok(()));
}

#[test]
fn a_reset_where_a_half_close_was_asked_for_says_what_the_client_did_instead() {
    assert_eq!(
        ended(&reset(Reason::CANCEL), "half_close"),
        Err("the client ended otherwise: a reset (CANCEL)".to_owned())
    );
}

#[test]
fn a_half_close_where_a_reset_was_asked_for_says_what_the_client_did_instead() {
    assert_eq!(
        ended(&ClientEnd::HalfClose, "reset:CANCEL"),
        Err("the client ended otherwise: a half-close".to_owned())
    );
}

#[test]
fn an_end_no_step_can_ask_for_is_named_as_no_end() {
    assert_eq!(
        ended(&ClientEnd::HalfClose, "hung_up"),
        Err("`hung_up` is no end".to_owned())
    );
}
