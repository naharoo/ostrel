use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use prost_types::Timestamp;
use std::time::Duration;

use ostrel_core::admission::{AdmittedCall, GroupLimits};
use ostrel_core::attachments::{Attachment, Finished};
use ostrel_core::dispatch::{DispatchPlan, GroupSelection};
use ostrel_proto::identifiers::{CallId, Ts};
use ostrel_proto::ostrel::gateway::v1::{
    BranchResult, Credits, Executed, Item, Outcome, OutcomeCode,
};

use super::*;

fn admitted() -> AdmittedCall {
    AdmittedCall {
        prefer: None,
        plan: DispatchPlan::Unicast,
        call_id: CallId::generate(),
        op: "acme.orders.v1.Orders/Create".parse().expect("an op id"),
        revision: 7,
        admitted_at: Ts::try_from(1_800_000_000_000_000).expect("an instant"),
        deadline: Ts::try_from(1_800_000_030_000_000).expect("an instant"),
        effective_timeout: Duration::from_secs(30),
        effective_wait_for_responder: Duration::ZERO,
        effective_max_attempts: 1,
        effective_attempt_timeout: None,
        attached: false,
        deprecated: true,
        selection: GroupSelection::Any,
        group_limits: GroupLimits::default(),
        exchange_pattern: ExchangePattern::RequestResponse,
        up_window: None,
        up_judge: None,
        log_trace: None,
        tenant: String::new(),
        encrypt_payloads: false,
    }
}

fn outcome() -> Outcome {
    Outcome {
        code: OutcomeCode::Ok.into(),
        executed: Executed::Yes.into(),
        attempts: 1,
        ..Outcome::default()
    }
}

#[test]
fn accepted_carries_what_the_admission_decided() {
    let admitted = admitted();

    let frame = accepted(&admitted, Duration::from_millis(2_500));

    assert_eq!(
        frame,
        InvokeServerFrame {
            frame: Some(Frame::Accepted(Accepted {
                call_id: admitted.call_id.to_string(),
                attached: false,
                deprecated: true,
                revision: 7,
                deadline: Some(Timestamp {
                    seconds: 1_800_000_030,
                    nanos: 0
                }),
                effective_timeout: Some(prost_types::Duration {
                    seconds: 30,
                    nanos: 0
                }),
                effective_max_attempts: 1,
                effective_wait_for_responder: Some(prost_types::Duration {
                    seconds: 0,
                    nanos: 0
                }),
                keepalive_interval: Some(prost_types::Duration {
                    seconds: 2,
                    nanos: 500_000_000
                }),
                up_credits: 0,
                up_credit_bytes: 0,
            }))
        }
    );
}

fn up_credits_of(frame: &InvokeServerFrame) -> (u32, u64) {
    match &frame.frame {
        Some(Frame::Accepted(accepted)) => (accepted.up_credits, accepted.up_credit_bytes),
        other => panic!("the frame is no Accepted: {other:?}"),
    }
}

#[test]
fn accepted_tells_the_caller_the_grant_of_up_its_node_counts_from() {
    let streaming = AdmittedCall {
        exchange_pattern: ExchangePattern::Channel,
        up_window: Some(ostrel_core::admission::stream_opening::Window {
            items: 16,
            bytes: 65_536,
        }),
        ..admitted()
    };

    let frame = accepted(&streaming, Duration::from_secs(30));

    assert_eq!(up_credits_of(&frame), (16, 65_536));
}

#[test]
fn accepted_saturates_a_window_of_items_the_wire_cannot_hold() {
    let streaming = AdmittedCall {
        exchange_pattern: ExchangePattern::StreamRequest,
        up_window: Some(ostrel_core::admission::stream_opening::Window {
            items: u64::from(u32::MAX) + 1,
            bytes: 7,
        }),
        ..admitted()
    };

    let frame = accepted(&streaming, Duration::from_secs(30));

    assert_eq!(up_credits_of(&frame), (u32::MAX, 7));
}

#[test]
fn accepted_of_a_call_with_no_up_channel_tells_no_grant() {
    let frame = accepted(&admitted(), Duration::from_secs(30));

    assert_eq!(up_credits_of(&frame), (0, 0));
}

#[test]
fn accepted_says_when_a_call_joined_an_existing_one() {
    let joined = AdmittedCall {
        plan: DispatchPlan::Unicast,
        attached: true,
        ..admitted()
    };

    let frame = accepted(&joined, Duration::from_millis(2_500));

    assert_eq!(
        frame.frame,
        Some(Frame::Accepted(Accepted {
            call_id: joined.call_id.to_string(),
            attached: true,
            deprecated: true,
            revision: 7,
            deadline: Some(Timestamp {
                seconds: 1_800_000_030,
                nanos: 0
            }),
            effective_timeout: Some(prost_types::Duration {
                seconds: 30,
                nanos: 0
            }),
            effective_max_attempts: 1,
            effective_wait_for_responder: Some(prost_types::Duration {
                seconds: 0,
                nanos: 0
            }),
            keepalive_interval: Some(prost_types::Duration {
                seconds: 2,
                nanos: 500_000_000
            }),
            up_credits: 0,
            up_credit_bytes: 0,
        }))
    );
}

#[test]
fn an_attachment_joins_an_existing_call_with_its_own_deadline() {
    let call_id = CallId::generate();
    let attachment = Attachment::new(
        call_id,
        Ts::try_from(1_800_000_012_500_000).expect("an instant"),
    );

    let frame = attached(&attachment, Duration::from_millis(2_500));

    assert_eq!(
        frame,
        InvokeServerFrame {
            frame: Some(Frame::Accepted(Accepted {
                call_id: call_id.to_string(),
                attached: true,
                deprecated: false,
                revision: 0,
                deadline: Some(Timestamp {
                    seconds: 1_800_000_012,
                    nanos: 500_000_000
                }),
                effective_timeout: None,
                effective_max_attempts: 0,
                effective_wait_for_responder: None,
                keepalive_interval: Some(prost_types::Duration {
                    seconds: 2,
                    nanos: 500_000_000
                }),
                up_credits: 0,
                up_credit_bytes: 0,
            }))
        }
    );
}

#[test]
fn a_final_frame_carries_the_outcome_and_the_response() {
    let frame = final_outcome(outcome(), b"the response");

    assert_eq!(
        frame,
        InvokeServerFrame {
            frame: Some(Frame::Final(Final {
                outcome: Some(outcome()),
                payload: b"the response".to_vec(),
                branches: Vec::new(),
            }))
        }
    );
}

#[test]
fn a_final_frame_of_a_call_without_a_response_carries_no_payload() {
    let refused = Outcome {
        code: OutcomeCode::Rejected.into(),
        executed: Executed::No.into(),
        detail: "unknown op".to_owned(),
        ..Outcome::default()
    };

    let frame = final_outcome(refused.clone(), &[]);

    assert_eq!(
        frame.frame,
        Some(Frame::Final(Final {
            outcome: Some(refused),
            payload: Vec::new(),
            branches: Vec::new(),
        }))
    );
}

#[test]
fn a_final_frame_of_a_finished_call_carries_its_outcome_response_and_branches() {
    let branches = vec![BranchResult {
        group: "east".to_owned(),
        outcome: Some(outcome()),
        payload: b"east".to_vec(),
    }];

    let frame = finished_frame(
        Finished {
            outcome: outcome(),
            response: b"the response".to_vec().into(),
            branches: branches.clone(),
        },
        usize::MAX,
    );

    assert_eq!(
        frame,
        InvokeServerFrame {
            frame: Some(Frame::Final(Final {
                outcome: Some(outcome()),
                payload: b"the response".to_vec(),
                branches,
            }))
        }
    );
}

/// A finished Broadcast of `groups` branches that each answered `size` bytes.
fn broadcast_of(groups: &[&str], size: usize) -> Finished {
    Finished {
        outcome: outcome(),
        response: Vec::new().into(),
        branches: groups
            .iter()
            .map(|group| BranchResult {
                group: (*group).to_owned(),
                outcome: Some(outcome()),
                payload: vec![7; size],
            })
            .collect(),
    }
}

fn encoded_size(frame: &InvokeServerFrame) -> usize {
    prost::Message::encoded_len(frame)
}

#[test]
fn a_final_that_fits_the_largest_message_exactly_is_sent_whole_and_one_byte_over_it_is_not() {
    let whole = finished_frame(broadcast_of(&["east", "west"], 40), usize::MAX);
    let size = encoded_size(&whole);

    assert_eq!(
        finished_frame(broadcast_of(&["east", "west"], 40), size),
        whole,
        "a message of exactly the limit is carried"
    );
    let over = finished_frame(broadcast_of(&["east", "west"], 40), size - 1);
    assert_ne!(over, whole, "a message one byte over the limit is not");
}

#[test]
fn a_broadcast_final_over_the_largest_message_ends_responder_failed_with_the_outcomes_of_its_branches()
 {
    let whole = finished_frame(broadcast_of(&["east", "west", "north"], 40), usize::MAX);

    let told = finished_frame(
        broadcast_of(&["east", "west", "north"], 40),
        encoded_size(&whole) - 1,
    );

    let Some(Frame::Final(told)) = told.frame else {
        panic!("a Final");
    };
    let ended = told.outcome.expect("an outcome");
    assert_eq!(
        (
            ended.code(),
            ended.executed(),
            ended.detail_code.as_str(),
            ended.attempts,
            told.payload
        ),
        (
            OutcomeCode::ResponderFailed,
            Executed::Yes,
            "PAYLOAD_TOO_LARGE",
            1,
            Vec::new()
        ),
        "the call ran and its answers together do not fit the listener"
    );
    assert_eq!(
        told.branches,
        ["east", "west", "north"]
            .iter()
            .map(|group| BranchResult {
                group: (*group).to_owned(),
                outcome: Some(outcome()),
                payload: Vec::new(),
            })
            .collect::<Vec<_>>(),
        "each branch keeps its outcome and tells no payload"
    );
}

#[test]
fn a_final_whose_outcomes_of_branches_alone_pass_the_largest_message_tells_the_outcome_of_the_call_and_no_branch()
 {
    let finished = broadcast_of(&["east", "west", "north"], 400);
    let whole = finished_frame(finished.clone(), usize::MAX);
    let without_payloads = finished_frame(finished.clone(), encoded_size(&whole) - 1);
    let limit = encoded_size(&without_payloads) - 1;

    let told = finished_frame(finished, limit);

    assert!(
        encoded_size(&told) <= limit,
        "the frame fits the largest message: {} bytes over a limit of {limit}",
        encoded_size(&told)
    );
    let Some(Frame::Final(told)) = told.frame else {
        panic!("a Final");
    };
    assert_eq!(
        told.outcome.expect("an outcome").detail_code,
        "PAYLOAD_TOO_LARGE"
    );
    assert_eq!(told.branches, Vec::new(), "no branch is told");
}

fn status_of(
    state: ostrel_proto::ostrel::gateway::v1::CallState,
    size: usize,
) -> ostrel_proto::ostrel::gateway::v1::CallStatus {
    let finished = broadcast_of(&["east", "west"], size);
    ostrel_proto::ostrel::gateway::v1::CallStatus {
        call_id: "c_01".to_owned(),
        state: state.into(),
        outcome: Some(finished.outcome),
        branches: finished.branches,
        ..Default::default()
    }
}

#[test]
fn a_status_that_fits_the_largest_message_is_told_as_it_is_and_one_that_does_not_is_not() {
    use ostrel_proto::ostrel::gateway::v1::CallState;
    let status = status_of(CallState::Completed, 40);
    let size = prost::Message::encoded_len(&status);

    assert_eq!(fit_call_status(status.clone(), size), status);
    assert_ne!(fit_call_status(status.clone(), size - 1), status);
}

#[test]
fn a_status_of_a_call_that_goes_on_is_told_without_its_branches_when_it_does_not_fit() {
    use ostrel_proto::ostrel::gateway::v1::CallState;
    let status = status_of(CallState::Running, 400);

    let told = fit_call_status(status.clone(), 100);

    assert_eq!(told.branches, Vec::new());
    assert_eq!(
        told.outcome, status.outcome,
        "its outcome so far is not a way it ended"
    );
}

#[test]
fn a_final_without_branches_is_sent_as_it_is_whatever_the_limit() {
    let finished = Finished {
        outcome: outcome(),
        response: vec![1; 64].into(),
        branches: Vec::new(),
    };

    let told = finished_frame(finished.clone(), 1);

    assert_eq!(
        told,
        finished_frame(finished, usize::MAX),
        "a response over the limit is refused by the transport, which a payload at a cap never reaches"
    );
}

#[test]
fn a_moved_frame_says_the_node_is_draining() {
    assert_eq!(
        moved().frame,
        Some(Frame::Moved(Moved {
            reason: "DRAINING".to_owned()
        }))
    );
}

#[test]
fn a_keepalive_frame_carries_nothing() {
    assert_eq!(keepalive().frame, Some(Frame::Keepalive(Keepalive {})));
}

#[test]
fn an_instant_on_the_wire_counts_from_the_unix_epoch() {
    assert_eq!(
        timestamp(Ts::UNIX_EPOCH),
        Timestamp {
            seconds: 0,
            nanos: 0
        }
    );
}

#[test]
fn an_instant_on_the_wire_keeps_its_microseconds() {
    assert_eq!(
        timestamp(Ts::try_from(1_800_000_000_000_001).expect("an instant")),
        Timestamp {
            seconds: 1_800_000_000,
            nanos: 1_000
        }
    );
}

#[test]
fn a_duration_on_the_wire_keeps_its_whole_and_fractional_seconds() {
    assert_eq!(
        wire_duration(Duration::from_millis(1_500)),
        prost_types::Duration {
            seconds: 1,
            nanos: 500_000_000
        }
    );
}

#[test]
fn a_zero_duration_on_the_wire_is_zero() {
    assert_eq!(
        wire_duration(Duration::ZERO),
        prost_types::Duration {
            seconds: 0,
            nanos: 0
        }
    );
}

#[test]
fn a_duration_longer_than_the_wire_holds_is_reported_as_the_longest_one() {
    assert_eq!(
        wire_duration(Duration::new(u64::MAX, 999_999_999)),
        prost_types::Duration {
            seconds: i64::MAX,
            nanos: 999_999_999
        }
    );
}

#[test]
fn a_branch_frame_carries_the_result_of_the_branch_unchanged() {
    let result = BranchResult {
        group: "eu".to_owned(),
        outcome: Some(Outcome {
            code: OutcomeCode::Ok.into(),
            ..Outcome::default()
        }),
        payload: b"the response".to_vec(),
    };

    assert_eq!(
        branch_frame(result.clone()),
        InvokeServerFrame {
            frame: Some(Frame::Branch(result)),
        }
    );
}

#[test]
fn a_progress_frame_carries_the_report_unchanged() {
    for report in [
        Progress {
            percent: Some(40),
            message: "exporting".to_owned(),
            at: Some(Timestamp {
                seconds: 3,
                nanos: 0,
            }),
        },
        Progress {
            percent: None,
            message: String::new(),
            at: None,
        },
    ] {
        assert_eq!(
            progress_frame(report.clone()),
            InvokeServerFrame {
                frame: Some(Frame::Progress(report)),
            }
        );
    }
}

#[test]
fn an_item_frame_carries_the_seq_and_the_payload_of_the_item() {
    assert_eq!(
        item_frame(7, b"abc".to_vec()),
        InvokeServerFrame {
            frame: Some(Frame::Item(Item {
                seq: 7,
                payload: b"abc".to_vec()
            }))
        }
    );
}

#[test]
fn a_credits_frame_carries_the_items_and_the_bytes_granted() {
    assert_eq!(
        credits_frame(3, 40),
        InvokeServerFrame {
            frame: Some(Frame::Credits(Credits {
                items: 3,
                bytes: 40
            }))
        }
    );
}
