use std::time::Duration;

use ostrel_core::responders::InvocationTypes;
use ostrel_proto::identifiers::{CallId, Ts};
use ostrel_proto::ostrel::gateway::v1::{
    ExchangePattern, Identity, TraceContext, session_server_frame::Frame,
};
use prost_types::Timestamp;

use super::*;
use crate::gateway::session::frames::wire_attempt;
use crate::gateway::test_support::{CLIENT, attempt_of, forwarded, invocation as claimed, reg_id};

fn delivered(claimed: &Invocation) -> wire::Invocation {
    delivered_with(claimed, None)
}

fn delivered_with(claimed: &Invocation, time_left: Option<Duration>) -> wire::Invocation {
    let Some(Frame::Invocation(invocation)) =
        invocation(claimed, reg_id(), &InvocationTypes::default(), time_left)
            .expect("the call's own data decodes")
            .frame
    else {
        panic!("an invocation frame");
    };
    invocation
}

#[test]
fn an_invocation_delivers_the_attempt_the_op_and_the_request_of_the_call_it_claimed() {
    let call_id = CallId::generate();
    let attempt = attempt_of(call_id);

    assert_eq!(
        delivered(&claimed(attempt.clone())),
        wire::Invocation {
            r#ref: Some(wire_attempt(&attempt)),
            op: "acme.orders.v1.Orders/Create".to_owned(),
            revision: 3,
            exchange_pattern: ExchangePattern::RequestResponse.into(),
            deadline: Some(Timestamp {
                seconds: 1_800_000_030,
                nanos: 0,
            }),
            attempt: 1,
            idempotency_key: String::new(),
            payload: Some(b"the request".to_vec()),
            metadata: [("x-acme-tenant".to_owned(), "acme".to_owned())]
                .into_iter()
                .collect(),
            trace: Some(TraceContext {
                traceparent: "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01".to_owned(),
                ..TraceContext::default()
            }),
            client: Some(Identity {
                id: CLIENT.to_owned(),
                ..Identity::default()
            }),
            user: None,
            tenant: String::new(),
            forwarded_token: String::new(),
            initial_credits: 0,
            lease_expires_at: Some(Timestamp {
                seconds: 1_800_000_030,
                nanos: 0,
            }),
            declared_errors: Vec::new(),
            progress_interval: None,
            attempt_deadline: None,
            request_type: String::new(),
            response_type: String::new(),
            stream: None,
            reg_id: reg_id().to_string(),
            time_left: None,
            initial_credit_bytes: 0,
        }
    );
}

#[test]
fn an_invocation_delivers_the_idempotency_key_of_a_call_that_carries_one() {
    let claimed = Invocation {
        idempotency_key: Some("order-4711".to_owned()),
        ..claimed(attempt_of(CallId::generate()))
    };

    assert_eq!(delivered(&claimed).idempotency_key, "order-4711");
}

#[test]
fn an_invocation_delivers_the_user_a_call_acts_for_and_the_token_it_forwards() {
    let claimed = Invocation {
        forward: forwarded(
            Some(Identity {
                id: "sub-99".to_owned(),
                ..Identity::default()
            }),
            b"the user token".to_vec(),
        ),
        ..claimed(attempt_of(CallId::generate()))
    };

    let delivered = delivered(&claimed);

    assert_eq!(
        delivered.user,
        Some(Identity {
            id: "sub-99".to_owned(),
            ..Identity::default()
        })
    );
    assert_eq!(delivered.forwarded_token, "the user token");
}

#[test]
fn an_invocation_whose_call_forwards_an_unreadable_token_is_refused() {
    let claimed = Invocation {
        forward: forwarded(None, vec![0xff, 0xfe]),
        ..claimed(attempt_of(CallId::generate()))
    };

    assert_eq!(
        invocation(&claimed, reg_id(), &InvocationTypes::default(), None),
        Err(UnreadableInvocation::ForwardedToken)
    );
}

#[test]
fn an_invocation_whose_calls_custom_metadata_does_not_decode_is_refused() {
    let claimed = Invocation {
        metadata: b"not an encoded message".to_vec().into(),
        ..claimed(attempt_of(CallId::generate()))
    };

    assert_eq!(
        invocation(&claimed, reg_id(), &InvocationTypes::default(), None),
        Err(UnreadableInvocation::Metadata)
    );
}

#[test]
fn an_invocation_whose_calls_identities_do_not_decode_is_refused() {
    let claimed = Invocation {
        forward: b"not an encoded message".to_vec().into(),
        ..claimed(attempt_of(CallId::generate()))
    };

    assert_eq!(
        invocation(&claimed, reg_id(), &InvocationTypes::default(), None),
        Err(UnreadableInvocation::Identities)
    );
}

#[test]
fn an_invocation_delivers_the_declared_errors_of_its_op_in_order() {
    let claimed = Invocation {
        declared_errors: vec![
            "acme.orders.v1.OutOfStock".to_owned(),
            "acme.orders.v1.PaymentDeclined".to_owned(),
        ],
        ..claimed(attempt_of(CallId::generate()))
    };

    assert_eq!(
        delivered(&claimed).declared_errors,
        vec![
            "acme.orders.v1.OutOfStock".to_owned(),
            "acme.orders.v1.PaymentDeclined".to_owned()
        ]
    );
}

#[test]
fn an_invocation_delivers_the_progress_interval_its_attempt_must_report_within() {
    let claimed = Invocation {
        progress_interval: Some(Duration::from_millis(1_500)),
        ..claimed(attempt_of(CallId::generate()))
    };

    assert_eq!(
        delivered(&claimed).progress_interval,
        Some(prost_types::Duration {
            seconds: 1,
            nanos: 500_000_000
        })
    );
}

#[test]
fn an_invocation_delivers_the_deadline_of_its_attempt() {
    let claimed = Invocation {
        attempt_deadline: Some(
            Ts::try_from(1_800_000_010_250_000).expect("the test instant is valid"),
        ),
        ..claimed(attempt_of(CallId::generate()))
    };

    assert_eq!(
        delivered(&claimed).attempt_deadline,
        Some(Timestamp {
            seconds: 1_800_000_010,
            nanos: 250_000_000
        })
    );
}

#[test]
fn an_invocation_delivers_the_tenant_of_its_call() {
    let claimed = Invocation {
        tenant: "acme".to_owned(),
        ..claimed(attempt_of(CallId::generate()))
    };

    assert_eq!(delivered(&claimed).tenant, "acme");
}

#[test]
fn an_invocation_delivers_the_request_and_response_types_it_is_given() {
    let types = InvocationTypes {
        request: "acme.orders.v1.CreateOrder".to_owned(),
        response: "acme.orders.v1.Order".to_owned(),
    };
    let Some(Frame::Invocation(delivered)) = invocation(
        &claimed(attempt_of(CallId::generate())),
        reg_id(),
        &types,
        None,
    )
    .expect("the call's own data decodes")
    .frame
    else {
        panic!("an invocation frame");
    };

    assert_eq!(
        (delivered.request_type, delivered.response_type),
        (
            "acme.orders.v1.CreateOrder".to_owned(),
            "acme.orders.v1.Order".to_owned()
        )
    );
}

#[test]
fn an_invocation_given_no_types_delivers_empty_ones() {
    let Some(Frame::Invocation(delivered)) = invocation(
        &claimed(attempt_of(CallId::generate())),
        reg_id(),
        &InvocationTypes::default(),
        None,
    )
    .expect("the call's own data decodes")
    .frame
    else {
        panic!("an invocation frame");
    };

    assert_eq!(
        (delivered.request_type, delivered.response_type),
        (String::new(), String::new())
    );
}

#[test]
fn an_invocation_delivers_the_time_its_attempt_has_left() {
    let claimed = claimed(attempt_of(CallId::generate()));

    assert_eq!(
        delivered_with(&claimed, Some(Duration::from_millis(7_250))).time_left,
        Some(prost_types::Duration {
            seconds: 7,
            nanos: 250_000_000
        })
    );
}

#[test]
fn an_invocation_whose_attempt_has_nothing_left_delivers_a_time_of_zero_not_none() {
    let claimed = claimed(attempt_of(CallId::generate()));

    assert_eq!(
        delivered_with(&claimed, Some(Duration::ZERO)).time_left,
        Some(prost_types::Duration {
            seconds: 0,
            nanos: 0
        })
    );
}

#[test]
fn an_invocation_given_no_time_left_leaves_the_field_unset_for_a_peer_that_does_not_know_it() {
    let claimed = claimed(attempt_of(CallId::generate()));

    assert_eq!(delivered_with(&claimed, None).time_left, None);
}
