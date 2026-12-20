use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU64, Ordering};

use ostrel_core::responders::{AttemptHeartbeat as ReportedAttempt, ProgressReport, ReportId};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AppError, AttemptHeartbeat, CancelAck, Deregister, Failure, GrantInvocations, Heartbeat,
    Progress, ReAuth, SessionClientFrame, SessionCredits, SessionHalfClose, SessionItem,
    session_client_frame::Frame,
};
use std::collections::HashMap;
use tonic::Code;

use super::*;
use crate::gateway::session::frames::wire_attempt;
use crate::gateway::test_support::{attempt_of, refused, reg_id};

fn report_id(number: u64) -> ReportId {
    ReportId::from_nonzero(NonZeroU64::new(number).expect("a test report id is not zero"))
}

/// A draw that answers the ids 1, 2, 3 and so on, one for each report it is asked for.
fn drawing_from_one() -> impl Fn() -> ReportId {
    let next = AtomicU64::new(1);
    move || report_id(next.fetch_add(1, Ordering::SeqCst))
}

fn asked(frame: Frame) -> Result<Asked, NotAsked> {
    asked_of(
        SessionClientFrame { frame: Some(frame) },
        &drawing_from_one(),
    )
}

fn registration_frame() -> wire::Register {
    wire::Register {
        reg_ref: "the-orders".to_owned(),
        reg_id: String::new(),
        group: "orders".to_owned(),
        ops: vec!["acme.orders.v1.Orders/Create".to_owned()],
        capacity: 2,
        descriptor_set: b"the contract".to_vec(),
        descriptor_hash: "sha256:abc".to_owned(),
        labels: HashMap::new(),
    }
}

#[test]
fn a_register_frame_asks_for_the_registration_it_describes() {
    assert_eq!(
        asked(Frame::Register(registration_frame())),
        Ok(Asked::Register {
            reg_ref: "the-orders".to_owned(),
            request: registration(registration_frame()),
        })
    );
}

#[test]
fn a_deregister_frame_names_the_registration_to_remove() {
    assert_eq!(
        asked(Frame::Deregister(Deregister {
            reg_id: reg_id().to_string(),
        })),
        Ok(Asked::Deregister(reg_id()))
    );
}

#[test]
fn a_deregister_frame_that_names_no_registration_is_refused() {
    let refusal = asked(Frame::Deregister(Deregister {
        reg_id: "not-a-registration".to_owned(),
    }))
    .expect_err("a deregister names a registration");

    assert_eq!(
        refused(&refusal.status()),
        (
            Code::InvalidArgument,
            "the frame names no registration: identifier must start with `r_`"
        )
    );
}

#[test]
fn a_grant_frame_names_the_registration_and_the_credits_it_adds() {
    assert_eq!(
        asked(Frame::Grant(GrantInvocations {
            reg_id: reg_id().to_string(),
            n: 3,
        })),
        Ok(Asked::Grant {
            reg_id: reg_id(),
            credits: 3,
        })
    );
}

#[test]
fn a_grant_frame_that_names_no_registration_is_refused() {
    let refusal = asked(Frame::Grant(GrantInvocations {
        reg_id: String::new(),
        n: 3,
    }))
    .expect_err("a grant names a registration");

    assert_eq!(
        refused(&refusal.status()),
        (
            Code::InvalidArgument,
            "the frame names no registration: identifier is empty"
        )
    );
}

#[test]
fn a_heartbeat_reports_the_attempts_its_responder_still_runs() {
    let attempt = attempt_of(CallId::generate());

    assert_eq!(
        asked(Frame::Heartbeat(Heartbeat {
            in_flight: vec![AttemptHeartbeat {
                r#ref: Some(wire_attempt(&attempt)),
                progress: None,
            }],
        })),
        Ok(Asked::Heartbeat(vec![ReportedAttempt {
            attempt,
            progress: None
        }]))
    );
}

#[test]
fn a_heartbeat_that_carries_progress_reports_it_with_its_attempt() {
    let attempt = attempt_of(CallId::generate());

    assert_eq!(
        asked(Frame::Heartbeat(Heartbeat {
            in_flight: vec![AttemptHeartbeat {
                r#ref: Some(wire_attempt(&attempt)),
                progress: Some(Progress {
                    percent: Some(40),
                    message: "halfway".to_owned(),
                    at: None,
                }),
            }],
        })),
        Ok(Asked::Heartbeat(vec![ReportedAttempt {
            attempt,
            progress: Some(
                ProgressReport::new(Some(40), "halfway".to_owned(), report_id(1))
                    .expect("a valid report")
            ),
        }]))
    );
}

#[test]
fn each_report_of_a_heartbeat_is_given_an_id_of_its_own_and_an_entry_without_a_report_none() {
    let report = || {
        Some(Progress {
            percent: Some(40),
            message: "halfway".to_owned(),
            at: None,
        })
    };
    let attempts = [
        attempt_of(CallId::generate()),
        attempt_of(CallId::generate()),
        attempt_of(CallId::generate()),
    ];
    let heartbeat = |attempt: &AttemptRef, progress| AttemptHeartbeat {
        r#ref: Some(wire_attempt(attempt)),
        progress,
    };

    let asked = asked(Frame::Heartbeat(Heartbeat {
        in_flight: vec![
            heartbeat(&attempts[0], report()),
            heartbeat(&attempts[1], None),
            heartbeat(&attempts[2], report()),
        ],
    }));

    let Ok(Asked::Heartbeat(entries)) = asked else {
        panic!("a heartbeat is asked: {asked:?}");
    };
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.progress.clone())
            .collect::<Vec<_>>(),
        vec![
            Some(
                ProgressReport::new(Some(40), "halfway".to_owned(), report_id(1))
                    .expect("a valid report")
            ),
            None,
            Some(
                ProgressReport::new(Some(40), "halfway".to_owned(), report_id(2))
                    .expect("a valid report")
            ),
        ],
        "two reports of equal content are two reports, and no draw is spent on an entry without one"
    );
}

#[test]
fn a_heartbeat_that_still_carries_the_removed_regs_is_handled_as_one_without_them() {
    use prost::Message;

    let attempt = attempt_of(CallId::generate());
    let mut heartbeat = Heartbeat {
        in_flight: vec![AttemptHeartbeat {
            r#ref: Some(wire_attempt(&attempt)),
            progress: None,
        }],
    }
    .encode_to_vec();
    heartbeat.extend_from_slice(&[0x12, 0x07, 0x0a, 0x03, b'a', b'b', b'c', 0x10, 0x02]);
    let mut frame = vec![
        0x2a,
        u8::try_from(heartbeat.len()).expect("a short heartbeat"),
    ];
    frame.extend_from_slice(&heartbeat);

    let received = SessionClientFrame::decode(frame.as_slice()).expect("regs is skipped");

    assert_eq!(
        asked_of(received, &drawing_from_one()),
        Ok(Asked::Heartbeat(vec![ReportedAttempt {
            attempt,
            progress: None
        }]))
    );
}

fn heartbeat_reporting(percent: Option<u32>, message: String) -> Frame {
    Frame::Heartbeat(Heartbeat {
        in_flight: vec![AttemptHeartbeat {
            r#ref: Some(wire_attempt(&attempt_of(CallId::generate()))),
            progress: Some(Progress {
                percent,
                message,
                at: None,
            }),
        }],
    })
}

#[test]
fn a_heartbeat_whose_progress_percent_is_over_one_hundred_is_refused() {
    let refusal =
        asked(heartbeat_reporting(Some(101), String::new())).expect_err("a percent is 0 to 100");

    assert_eq!(
        refused(&refusal.status()),
        (
            Code::InvalidArgument,
            "the progress report of the heartbeat is not one: a progress percent is 0 to 100, not 101"
        )
    );
}

#[test]
fn a_heartbeat_whose_progress_message_is_over_the_limit_is_refused() {
    let refusal = asked(heartbeat_reporting(None, "m".repeat(257)))
        .expect_err("a message is at most 256 characters");

    assert_eq!(
        refused(&refusal.status()),
        (
            Code::InvalidArgument,
            "the progress report of the heartbeat is not one: a progress message is at most 256 characters, not 257"
        )
    );
}

#[test]
fn a_heartbeat_whose_progress_is_at_both_limits_is_asked_for() {
    assert!(
        asked(heartbeat_reporting(Some(100), "m".repeat(256))).is_ok(),
        "100 percent and 256 characters are within the limits"
    );
}

#[test]
fn a_heartbeat_with_one_invalid_report_among_valid_ones_is_refused_whole() {
    let valid = AttemptHeartbeat {
        r#ref: Some(wire_attempt(&attempt_of(CallId::generate()))),
        progress: None,
    };
    let invalid = AttemptHeartbeat {
        r#ref: Some(wire_attempt(&attempt_of(CallId::generate()))),
        progress: Some(Progress {
            percent: Some(500),
            message: String::new(),
            at: None,
        }),
    };

    let refusal = asked(Frame::Heartbeat(Heartbeat {
        in_flight: vec![valid, invalid],
    }))
    .expect_err("one report is invalid");

    assert_eq!(refusal.status().code(), Code::InvalidArgument);
}

#[test]
fn a_heartbeat_that_reports_an_attempt_of_no_call_is_refused() {
    let refusal = asked(Frame::Heartbeat(Heartbeat {
        in_flight: vec![AttemptHeartbeat {
            r#ref: None,
            progress: None,
        }],
    }))
    .expect_err("a heartbeat reports attempts");

    assert_eq!(
        refused(&refusal.status()),
        (Code::InvalidArgument, "the frame names no attempt")
    );
}

#[test]
fn a_result_frame_reports_the_response_of_a_handler_that_returned() {
    let attempt = attempt_of(CallId::generate());

    assert_eq!(
        asked(Frame::Result(wire::Result {
            r#ref: Some(wire_attempt(&attempt)),
            result: Some(wire::result::Result::Payload(b"the response".to_vec())),
        })),
        Ok(Asked::Reported {
            attempt,
            result: ReportedResult::Response(b"the response".to_vec()),
        })
    );
}

#[test]
fn a_result_frame_reports_a_declared_error_a_handler_returned() {
    let attempt = attempt_of(CallId::generate());

    assert_eq!(
        asked(Frame::Result(wire::Result {
            r#ref: Some(wire_attempt(&attempt)),
            result: Some(wire::result::Result::AppError(AppError {
                r#type: "acme.orders.v1.OutOfStock".to_owned(),
                payload: b"the error".to_vec(),
                retryable: false,
                message: "out of stock".to_owned(),
            })),
        })),
        Ok(Asked::Reported {
            attempt,
            result: ReportedResult::AppError {
                r#type: "acme.orders.v1.OutOfStock".to_owned(),
                payload: b"the error".to_vec(),
                retryable: false,
                message: "out of stock".to_owned(),
            },
        })
    );
}

#[test]
fn a_result_frame_reports_a_handler_that_failed() {
    let attempt = attempt_of(CallId::generate());

    assert_eq!(
        asked(Frame::Result(wire::Result {
            r#ref: Some(wire_attempt(&attempt)),
            result: Some(wire::result::Result::Failure(Failure {
                detail: "the handler panicked".to_owned(),
                detail_code: "HANDLER_PANIC".to_owned(),
            })),
        })),
        Ok(Asked::Reported {
            attempt,
            result: ReportedResult::Failure {
                detail: "the handler panicked".to_owned(),
                detail_code: "HANDLER_PANIC".to_owned(),
            },
        })
    );
}

#[test]
fn a_result_frame_acknowledges_a_cancel() {
    let attempt = attempt_of(CallId::generate());

    assert_eq!(
        asked(Frame::Result(wire::Result {
            r#ref: Some(wire_attempt(&attempt)),
            result: Some(wire::result::Result::Cancelled(CancelAck {})),
        })),
        Ok(Asked::Reported {
            attempt,
            result: ReportedResult::Cancelled,
        })
    );
}

#[test]
fn a_result_frame_that_reports_nothing_is_refused() {
    let attempt = attempt_of(CallId::generate());

    let refusal = asked(Frame::Result(wire::Result {
        r#ref: Some(wire_attempt(&attempt)),
        result: None,
    }))
    .expect_err("a result reports something");

    assert_eq!(
        refused(&refusal.status()),
        (Code::InvalidArgument, "the result frame carries no result")
    );
}

#[test]
fn a_result_frame_that_names_no_attempt_is_refused() {
    let refusal = asked(Frame::Result(wire::Result {
        r#ref: None,
        result: Some(wire::result::Result::Cancelled(CancelAck {})),
    }))
    .expect_err("a result names an attempt");

    assert_eq!(
        refused(&refusal.status()),
        (Code::InvalidArgument, "the frame names no attempt")
    );
}

#[test]
fn a_reauth_frame_carries_the_token_that_renews_the_session() {
    assert_eq!(
        asked(Frame::Reauth(ReAuth {
            access_token: "the-new-token".to_owned(),
        })),
        Ok(Asked::ReAuth("the-new-token".to_owned()))
    );
}

#[test]
fn a_drain_frame_asks_the_node_to_stop_sending_invocations() {
    assert_eq!(asked(Frame::Drain(wire::Drain {})), Ok(Asked::Drain));
}

#[test]
fn a_second_hello_on_one_session_is_refused() {
    let refusal =
        asked(Frame::Hello(wire::Hello::default())).expect_err("a session is opened once");

    assert_eq!(
        refused(&refusal.status()),
        (Code::InvalidArgument, "a session is opened by one hello")
    );
}

#[test]
fn a_session_frame_that_carries_no_frame_is_refused() {
    let refusal = asked_of(SessionClientFrame { frame: None }, &drawing_from_one())
        .expect_err("a frame carries a frame");

    assert_eq!(
        refused(&refusal.status()),
        (Code::InvalidArgument, "the session frame carries no frame")
    );
}

#[test]
fn the_item_of_a_stream_asks_for_an_item_for_the_caller_of_the_attempt() {
    let attempt = attempt_of(CallId::generate());

    let asked = asked(Frame::Item(SessionItem {
        r#ref: Some(wire_attempt(&attempt)),
        seq: 7,
        payload: b"an item".to_vec(),
    }));

    assert_eq!(
        asked,
        Ok(Asked::StreamItem {
            attempt,
            seq: 7,
            payload: b"an item".to_vec()
        })
    );
}

#[test]
fn the_credits_of_a_stream_ask_for_credits_for_the_caller_of_the_attempt() {
    let attempt = attempt_of(CallId::generate());

    let asked = asked(Frame::StreamCredits(SessionCredits {
        r#ref: Some(wire_attempt(&attempt)),
        items: 4,
        bytes: 900,
    }));

    assert_eq!(
        asked,
        Ok(Asked::StreamCredits {
            attempt,
            items: 4,
            bytes: 900
        })
    );
}

#[test]
fn the_half_close_of_a_stream_asks_for_its_end_as_the_responder_numbered_it() {
    let attempt = attempt_of(CallId::generate());

    let asked = asked(Frame::HalfClose(SessionHalfClose {
        r#ref: Some(wire_attempt(&attempt)),
        seq: 3,
    }));

    assert_eq!(asked, Ok(Asked::StreamHalfClose { attempt, seq: 3 }));
}

#[test]
fn a_stream_frame_that_names_no_attempt_is_refused() {
    let frames = [
        Frame::Item(SessionItem {
            r#ref: None,
            seq: 1,
            payload: Vec::new(),
        }),
        Frame::StreamCredits(SessionCredits {
            r#ref: None,
            items: 1,
            bytes: 0,
        }),
        Frame::HalfClose(SessionHalfClose {
            r#ref: None,
            seq: 1,
        }),
    ];
    for frame in frames {
        let refusal = asked(frame.clone()).expect_err("a stream frame names its attempt");

        assert_eq!(
            refusal,
            NotAsked::Violated(ProtocolViolation::NoAttempt),
            "{frame:?}"
        );
    }
}
