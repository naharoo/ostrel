use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{
    ExchangePattern, Identity, TraceContext, session_server_frame::Frame,
};
use prost_types::Timestamp;

use super::*;
use crate::gateway::session::frames::wire_attempt;
use crate::gateway::test_support::{CLIENT, attempt_of, forwarded, invocation as claimed};

fn delivered(claimed: &Invocation) -> wire::Invocation {
    let Some(Frame::Invocation(invocation)) = invocation(claimed)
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
        invocation(&claimed),
        Err(UnreadableInvocation::ForwardedToken)
    );
}

#[test]
fn an_invocation_whose_calls_custom_metadata_does_not_decode_is_refused() {
    let claimed = Invocation {
        metadata: b"not an encoded message".to_vec().into(),
        ..claimed(attempt_of(CallId::generate()))
    };

    assert_eq!(invocation(&claimed), Err(UnreadableInvocation::Metadata));
}

#[test]
fn an_invocation_whose_calls_identities_do_not_decode_is_refused() {
    let claimed = Invocation {
        forward: b"not an encoded message".to_vec().into(),
        ..claimed(attempt_of(CallId::generate()))
    };

    assert_eq!(invocation(&claimed), Err(UnreadableInvocation::Identities));
}
