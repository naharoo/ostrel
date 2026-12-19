use ostrel_gateway_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, GroupName, OpId,
};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_values::Ts;

use super::*;

fn attempt_moving(left: AttemptPhase, entered: AttemptPhase) -> AttemptMove {
    AttemptMove {
        attempt: AttemptRef {
            call_id: CallId::generate(),
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        },
        op: "acme.orders.v1.Orders/Create".parse::<OpId>().unwrap(),
        group: GroupName::try_from("payments").unwrap(),
        left,
        entered,
        outcome: None,
    }
}

fn call_moving(left: CallState, entered: CallState) -> CallMove {
    CallMove {
        sampled: false,
        trace_id: None,
        op: "acme.orders.v1.Orders/Create".parse::<OpId>().unwrap(),
        exchange_pattern: ExchangePattern::RequestResponse,
        admitted_at: Ts::UNIX_EPOCH,
        left,
        entered,
        outcome: None,
        led_to: LedTo::Nothing,
    }
}

#[test]
fn an_attempt_ended_by_a_move_only_when_it_entered_ended_from_another_phase() {
    let phases = [
        AttemptPhase::Running,
        AttemptPhase::Stopping,
        AttemptPhase::Ended,
    ];
    for left in phases {
        for entered in phases {
            assert_eq!(
                attempt_moving(left, entered).ended_it(),
                entered == AttemptPhase::Ended && left != AttemptPhase::Ended,
                "{left:?} to {entered:?}"
            );
        }
    }
}

#[test]
fn a_call_completed_by_a_move_only_when_it_entered_completed_from_another_state() {
    let states = [
        CallState::Admitted,
        CallState::Running,
        CallState::Completed,
    ];
    for left in states {
        for entered in states {
            assert_eq!(
                call_moving(left, entered).completed_it(),
                entered == CallState::Completed && left != CallState::Completed,
                "{left:?} to {entered:?}"
            );
        }
    }
}
