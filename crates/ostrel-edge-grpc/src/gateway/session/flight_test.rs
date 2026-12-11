use std::time::Duration;

use ostrel_core::responders::ReportedResult;
use ostrel_proto::identifiers::{CallId, RegId};

use super::*;
use crate::gateway::session::use_cases::Session;
use crate::gateway::test_support::{FakeNode, attempt_of, reg_id};

fn report() -> ReportedResult {
    ReportedResult::Response(b"done".to_vec())
}

#[test]
fn a_flight_with_nothing_in_it_is_idle_and_has_room() {
    let flight = Flight::default();

    assert!(flight.is_idle());
    assert!(flight.has_room());
}

#[test]
fn what_waits_for_a_step_counts_against_the_room_for_frames() {
    let mut flight = Flight::default();
    for _ in 0..STEPS_IN_FLIGHT - 1 {
        flight.park_report(attempt_of(CallId::generate()), report());
    }
    assert!(flight.has_room(), "one below the bound still reads a frame");

    flight.park_heartbeat(Vec::new());

    assert!(!flight.has_room(), "at the bound no frame is read");
    assert!(!flight.is_idle(), "what waits is not idle");
}

#[test]
fn a_registration_wanted_twice_is_one_want_and_a_forgotten_one_is_none() {
    let mut flight = Flight::default();
    let reg_id: RegId = reg_id();

    flight.want(reg_id);
    flight.want(reg_id);
    assert_eq!(flight.wanted.len(), 1);

    flight.forget(&reg_id);
    assert!(flight.wanted.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_report_waits_for_the_earlier_report_of_its_attempt_and_the_others_go_on() {
    let node = FakeNode::new();
    node.will_complete(Ok(()))
        .will_complete(Ok(()))
        .will_complete(Ok(()));
    let completions = node.will_hold_the_completions();
    let service = node.service();
    let mut session = Session {
        instance: (service.responders.instance)(crate::gateway::test_support::session_token()),
        registrations: ostrel_core::responders::SessionRegistrations::default(),
    };
    let mut flight = Flight::default();
    let first = attempt_of(CallId::generate());
    let other = attempt_of(CallId::generate());
    flight.park_report(first.clone(), report());
    flight.park_report(first.clone(), report());
    flight.park_report(other.clone(), report());

    flight.start_due(&service, &mut session, Claims::Any);
    tokio::time::sleep(Duration::from_nanos(1)).await;

    assert_eq!(
        node.asked()
            .completed
            .iter()
            .map(|(attempt, _result)| attempt.clone())
            .collect::<Vec<_>>(),
        vec![first.clone(), other.clone()],
        "the second report of the first attempt waits; the other attempt's goes on"
    );
    let mut ended = Vec::new();
    for _ in 0..2 {
        completions.open_one();
        let Some(Ok(Done::Report(attempt, recorded))) = flight.next_ended().await else {
            panic!("a recording ended");
        };
        assert_eq!(recorded, Ok(()));
        ended.push(attempt);
    }
    ended.sort_by_key(|attempt| attempt.call_id.to_string());
    let mut expected = vec![first.clone(), other.clone()];
    expected.sort_by_key(|attempt| attempt.call_id.to_string());
    assert_eq!(
        ended, expected,
        "the two recordings in flight end, whichever first"
    );
    flight.start_due(&service, &mut session, Claims::Any);
    tokio::time::sleep(Duration::from_nanos(1)).await;
    assert_eq!(
        node.asked().completed.len(),
        3,
        "the waiting report begins once the first of its attempt ended"
    );
}
