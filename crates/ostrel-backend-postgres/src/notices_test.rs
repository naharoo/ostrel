use std::num::NonZeroU32;

use ostrel_backend::types::{
    CallState, Channel, Delivery, Event, QueueGroup, Seq, StreamDirection, StreamRef,
};
use ostrel_gateway_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, GroupName, OpId,
};
use ostrel_values::NodeId;

use super::*;
use crate::schema::SchemaName;

const LONGEST_POSTGRES_IDENTIFIER: usize = 63;

fn schema(name: &str) -> SchemaName {
    SchemaName::new(name).unwrap()
}

fn create() -> OpId {
    "acme.orders.v1.Orders/Create".parse().unwrap()
}

fn connections(count: u32) -> NonZeroU32 {
    NonZeroU32::new(count).unwrap()
}

fn attempt(call_id: CallId, branch: Branch, number: u32) -> AttemptRef {
    AttemptRef {
        call_id,
        branch,
        attempt: AttemptNumber::try_from(number).unwrap(),
    }
}

/// The event as the notice of its channel carries it, and the channel's name.
fn sent(channel: &Channel, event: &Event) -> (String, String) {
    let (name, record) = record(channel, event).unwrap();
    (name.clone(), format!("{name}\t{record}"))
}

#[test]
fn the_prefix_of_a_deployment_names_its_schema_by_the_hash_of_its_name() {
    assert_eq!(notice_prefix(&schema("a")), "ostrel_af63dc4c8601ec8c_");
}

#[test]
fn two_deployments_in_one_database_have_prefixes_of_their_own() {
    assert_ne!(
        notice_prefix(&schema("ostrel")),
        notice_prefix(&schema("ostrel2"))
    );
    assert_eq!(
        notice_prefix(&schema("ostrel")),
        notice_prefix(&schema("ostrel"))
    );
}

#[test]
fn every_channel_name_of_the_longest_schema_name_fits_a_postgres_identifier() {
    let longest = schema(&"s".repeat(LONGEST_POSTGRES_IDENTIFIER));
    let prefix = notice_prefix(&longest);

    let names: Vec<String> = (0..NOTICE_CHANNELS)
        .map(|index| notice_channel(&prefix, index))
        .collect();

    assert_eq!(names.len(), 16);
    assert!(
        names
            .iter()
            .all(|name| name.len() <= LONGEST_POSTGRES_IDENTIFIER),
        "{names:?}"
    );
    assert_eq!(
        names
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        16
    );
}

#[test]
fn a_channel_name_is_the_prefix_and_the_index() {
    assert_eq!(notice_channel("ostrel_ab_", 11), "ostrel_ab_11");
}

#[test]
fn the_listen_connections_share_the_postgres_channels_without_overlap_and_leave_none_out() {
    let of = |connection, count| -> Vec<u32> {
        listen_indexes(connection, connections(count)).collect()
    };

    assert_eq!(of(0, 1), (0..16).collect::<Vec<u32>>());
    assert_eq!(of(0, 3), [0, 3, 6, 9, 12, 15]);
    assert_eq!(of(1, 3), [1, 4, 7, 10, 13]);
    assert_eq!(of(2, 3), [2, 5, 8, 11, 14]);
    assert_eq!(of(20, 3), Vec::<u32>::new());
}

#[test]
fn every_event_is_sent_as_its_name_and_its_fields_separated_by_tabs() {
    let call_id = CallId::generate();
    let node_id = NodeId::generate();
    let cases = [
        (
            Channel::Contracts,
            Event::ContractsChanged { seq: Seq::from(7) },
            "contracts".to_owned(),
            "ContractsChanged\t7".to_owned(),
        ),
        (
            Channel::Membership,
            Event::MembershipChanged { op: create() },
            "membership".to_owned(),
            "MembershipChanged\tacme.orders.v1.Orders/Create".to_owned(),
        ),
        (
            Channel::Queue {
                op: create(),
                group: QueueGroup::Group("workers".parse::<GroupName>().unwrap()),
            },
            Event::Enqueued {
                op: create(),
                group: QueueGroup::Group("workers".parse::<GroupName>().unwrap()),
            },
            "queue:acme.orders.v1.Orders/Create:workers".to_owned(),
            "Enqueued\tacme.orders.v1.Orders/Create\tworkers".to_owned(),
        ),
        (
            Channel::Queue {
                op: create(),
                group: QueueGroup::Unassigned,
            },
            Event::Enqueued {
                op: create(),
                group: QueueGroup::Unassigned,
            },
            "queue:acme.orders.v1.Orders/Create:*".to_owned(),
            "Enqueued\tacme.orders.v1.Orders/Create\t*".to_owned(),
        ),
        (
            Channel::Call(call_id),
            Event::CallChanged {
                call_id,
                state: CallState::Backoff,
            },
            format!("call:{call_id}"),
            format!("CallChanged\t{call_id}\tBACKOFF"),
        ),
        (
            Channel::Call(call_id),
            Event::StreamActivity {
                stream: StreamRef {
                    call_id,
                    direction: StreamDirection::Down,
                },
            },
            format!("call:{call_id}"),
            format!("StreamActivity\t{call_id}\tdown"),
        ),
        (
            Channel::Node(node_id),
            Event::CancelAttempt {
                attempt: attempt(call_id, Branch::Unicast, 2),
                reason: "caller gave up".to_owned(),
            },
            format!("node:{node_id}"),
            format!("CancelAttempt\t{call_id}\t\t2\tcaller gave up"),
        ),
        (
            Channel::Node(node_id),
            Event::CancelAttempt {
                attempt: attempt(call_id, Branch::Group("east".parse().unwrap()), 1),
                reason: "SUPERSEDED".to_owned(),
            },
            format!("node:{node_id}"),
            format!("CancelAttempt\t{call_id}\teast\t1\tSUPERSEDED"),
        ),
    ];

    for (channel, event, name, expected) in cases {
        assert_eq!(
            record(&channel, &event).unwrap(),
            (name, expected),
            "{event:?}"
        );
    }
}

#[test]
fn what_is_sent_is_read_back_as_the_channel_and_the_event_it_was() {
    let call_id = CallId::generate();
    let events = [
        (
            Channel::Contracts,
            Event::ContractsChanged {
                seq: Seq::from(u64::MAX),
            },
        ),
        (
            Channel::Membership,
            Event::MembershipChanged { op: create() },
        ),
        (
            Channel::Queue {
                op: create(),
                group: QueueGroup::Unassigned,
            },
            Event::Enqueued {
                op: create(),
                group: QueueGroup::Unassigned,
            },
        ),
        (
            Channel::Queue {
                op: create(),
                group: QueueGroup::Group("workers".parse().unwrap()),
            },
            Event::Enqueued {
                op: create(),
                group: QueueGroup::Group("workers".parse().unwrap()),
            },
        ),
        (
            Channel::Call(call_id),
            Event::CallChanged {
                call_id,
                state: CallState::Completed,
            },
        ),
        (
            Channel::Call(call_id),
            Event::StreamActivity {
                stream: StreamRef {
                    call_id,
                    direction: StreamDirection::Up,
                },
            },
        ),
        (
            Channel::Node(NodeId::generate()),
            Event::CancelAttempt {
                attempt: attempt(call_id, Branch::Group("east".parse().unwrap()), 9),
                reason: "a reason\twith a tab\nand a line".to_owned(),
            },
        ),
        (
            Channel::Node(NodeId::generate()),
            Event::CancelAttempt {
                attempt: attempt(call_id, Branch::Unicast, 1),
                reason: String::new(),
            },
        ),
    ];

    for (channel, event) in events {
        let (name, notice) = sent(&channel, &event);

        assert_eq!(
            decode(&notice).unwrap(),
            Notice {
                channel: name,
                event: event.clone(),
            },
            "{event:?}"
        );
    }
}

#[test]
fn every_state_of_a_call_is_read_back() {
    let call_id = CallId::generate();
    for state in crate::call_record::CALL_STATES {
        let event = Event::CallChanged { call_id, state };
        let (_name, notice) = sent(&Channel::Call(call_id), &event);

        assert_eq!(decode(&notice).unwrap().event, event);
    }
}

#[test]
fn an_event_its_channel_does_not_carry_is_not_sent() {
    let call_id = CallId::generate();

    let error = record(
        &Channel::Contracts,
        &Event::CallChanged {
            call_id,
            state: CallState::Running,
        },
    )
    .unwrap_err();

    assert_eq!(
        error,
        NotifyError::NotCarried {
            channel: Channel::Contracts,
            event: Box::new(Event::CallChanged {
                call_id,
                state: CallState::Running,
            }),
        }
    );
    assert_eq!(
        error.to_string(),
        format!(
            "channel contracts does not carry CallChanged {{ call_id: {call_id:?}, state: Running }}"
        )
    );
}

#[test]
fn a_delivery_notice_is_nobodys_to_send() {
    let error = record(&Channel::Contracts, &Event::Delivery(Delivery::Resumed)).unwrap_err();

    assert_eq!(
        error,
        NotifyError::NotCarried {
            channel: Channel::Contracts,
            event: Box::new(Event::Delivery(Delivery::Resumed)),
        }
    );
}

#[test]
fn a_notice_of_the_most_bytes_postgres_takes_is_sent_and_one_byte_more_is_not() {
    let call_id = CallId::generate();
    let node_id = NodeId::generate();
    let channel = Channel::Node(node_id);
    let event = |reason: String| Event::CancelAttempt {
        attempt: attempt(call_id, Branch::Unicast, 1),
        reason,
    };
    let (_name, empty) = sent(&channel, &event(String::new()));
    let room = MAX_NOTICE_BYTES - empty.len();

    let fits = record(&channel, &event("r".repeat(room)));
    let one_over = record(&channel, &event("r".repeat(room + 1)));

    assert!(fits.is_ok(), "{fits:?}");
    assert_eq!(
        one_over.unwrap_err(),
        NotifyError::TooLong {
            bytes: MAX_NOTICE_BYTES + 1,
            most: MAX_NOTICE_BYTES,
        }
    );
}

#[test]
fn a_notice_that_is_not_one_of_ours_is_refused_with_what_is_wrong_with_it() {
    let call_id = CallId::generate();
    let cases = [
        ("", NoticeError::NoEvent),
        ("contracts", NoticeError::NoEvent),
        (
            "contracts\tSomethingElse\t1",
            NoticeError::UnknownEvent {
                event: "SomethingElse".to_owned(),
            },
        ),
        (
            "contracts\tContractsChanged",
            NoticeError::MissingField { field: "seq" },
        ),
        (
            "contracts\tContractsChanged\tseven",
            NoticeError::InvalidField {
                field: "seq",
                value: "seven".to_owned(),
            },
        ),
        (
            "membership\tMembershipChanged",
            NoticeError::MissingField { field: "op" },
        ),
        (
            "membership\tMembershipChanged\t",
            NoticeError::InvalidField {
                field: "op",
                value: String::new(),
            },
        ),
        (
            "queue:x:y\tEnqueued\tacme.orders.v1.Orders/Create",
            NoticeError::MissingField { field: "group" },
        ),
        (
            &format!("call:{call_id}\tCallChanged\t{call_id}\tHALF_DONE"),
            NoticeError::InvalidField {
                field: "state",
                value: "HALF_DONE".to_owned(),
            },
        ),
        (
            &format!("call:{call_id}\tStreamActivity\t{call_id}\tsideways"),
            NoticeError::InvalidField {
                field: "direction",
                value: "sideways".to_owned(),
            },
        ),
        (
            &format!("node:x\tCancelAttempt\t{call_id}\t\t0\tr"),
            NoticeError::InvalidField {
                field: "attempt",
                value: "0".to_owned(),
            },
        ),
        (
            &format!("node:x\tCancelAttempt\t{call_id}\t\t1"),
            NoticeError::MissingField { field: "reason" },
        ),
    ];

    for (notice, expected) in cases {
        assert_eq!(decode(notice).unwrap_err(), expected, "{notice:?}");
    }
}

#[test]
fn a_refused_notice_says_what_is_wrong_in_words() {
    assert_eq!(
        NoticeError::MissingField { field: "op" }.to_string(),
        "the notice has no `op` field"
    );
    assert_eq!(
        NoticeError::InvalidField {
            field: "seq",
            value: "x".to_owned()
        }
        .to_string(),
        "the `seq` field \"x\" is invalid"
    );
    assert_eq!(
        NoticeError::UnknownEvent {
            event: "Nope".to_owned()
        }
        .to_string(),
        "\"Nope\" is not an event the Postgres backend publishes"
    );
    assert_eq!(
        NoticeError::NoEvent.to_string(),
        "the notice names no event"
    );
}
