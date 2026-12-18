use std::collections::BTreeMap;

use ostrel_auth::cel::{AttributeValue, Attributes};
use ostrel_proto::frame_bounds::{
    MAX_IDENTITY_BYTES, MAX_TENANT_BYTES, MAX_TRACE_CONTEXT_BYTES, MAX_USER_TOKEN_BYTES,
};
use ostrel_proto::ostrel::gateway::v1::{RejectReason, TraceContext};

use super::*;
use crate::admission::rejection::Rejection;

fn attributes(entries: &[(&str, AttributeValue)]) -> Attributes {
    entries
        .iter()
        .map(|(name, value)| ((*name).to_owned(), value.clone()))
        .collect::<BTreeMap<_, _>>()
        .into_iter()
        .collect()
}

fn text(bytes: usize) -> AttributeValue {
    AttributeValue::String("a".repeat(bytes))
}

#[test]
fn a_user_token_at_its_bound_is_carried() {
    assert_eq!(user_token(&"t".repeat(MAX_USER_TOKEN_BYTES)), Ok(()));
}

#[test]
fn a_user_token_over_its_bound_is_refused_with_the_field_and_the_sizes() {
    assert_eq!(
        user_token(&"t".repeat(MAX_USER_TOKEN_BYTES + 1)),
        Err(FieldTooLarge {
            field: BoundedField::UserToken,
            bytes: MAX_USER_TOKEN_BYTES + 1,
            max: MAX_USER_TOKEN_BYTES,
        })
    );
}

#[test]
fn a_tenant_at_its_bound_is_carried_and_one_byte_over_is_refused() {
    assert_eq!(tenant(&"a".repeat(MAX_TENANT_BYTES)), Ok(()));
    assert_eq!(
        tenant(&"a".repeat(MAX_TENANT_BYTES + 1)),
        Err(FieldTooLarge {
            field: BoundedField::Tenant,
            bytes: MAX_TENANT_BYTES + 1,
            max: MAX_TENANT_BYTES,
        })
    );
}

/// What the identity of a user takes in a message, measured by encoding the message itself.
fn encoded_identity(user: &Attributes) -> usize {
    use prost::Message as _;
    crate::admission::user_identity::user_identity(user)
        .expect("the user has a subject")
        .encoded_len()
}

/// Attributes of a user named `subject` with one more text attribute `p` of `filler` bytes.
fn user_with_filler(filler: usize) -> Attributes {
    attributes(&[("subject", text(5)), ("p", text(filler))])
}

#[test]
fn an_identity_counts_what_it_takes_in_a_message_beside_the_bytes_of_its_names_and_values() {
    let subject_alone = attributes(&[("subject", AttributeValue::String("abc".to_owned()))]);
    let with_a_number = attributes(&[
        ("subject", AttributeValue::String("s".to_owned())),
        ("n", AttributeValue::Int(-1)),
    ]);
    let without_a_subject = attributes(&[("flag", AttributeValue::Bool(true))]);

    assert_eq!(identity_bytes(&subject_alone), 5 + 18);
    assert_eq!(identity_bytes(&with_a_number), 3 + 16 + 9);
    assert_eq!(
        identity_bytes(&without_a_subject),
        12,
        "attributes with no subject are counted too: the record holds them"
    );
}

#[test]
fn an_identity_of_many_small_attributes_counts_the_framing_each_one_adds() {
    let many: Attributes = std::iter::once(("subject".to_owned(), text(1)))
        .chain((0..1000).map(|index| (format!("a{index}"), AttributeValue::Bool(true))))
        .collect::<BTreeMap<_, _>>()
        .into_iter()
        .collect();

    assert_eq!(
        identity(&many),
        Err(FieldTooLarge {
            field: BoundedField::Identity,
            bytes: encoded_identity(&many),
            max: MAX_IDENTITY_BYTES,
        }),
        "a thousand flags are about 5 KB of names and values and over 8 KB in a message"
    );
}

#[test]
fn an_identity_at_its_bound_in_a_message_is_carried_and_one_byte_over_is_refused() {
    let filler = (0..MAX_IDENTITY_BYTES)
        .rev()
        .find(|filler| encoded_identity(&user_with_filler(*filler)) <= MAX_IDENTITY_BYTES)
        .expect("a filler fits");
    let at_bound = user_with_filler(filler);
    let over = user_with_filler(filler + 1);

    assert_eq!(encoded_identity(&at_bound), MAX_IDENTITY_BYTES);
    assert_eq!(identity(&at_bound), Ok(()));
    assert_eq!(
        identity(&over),
        Err(FieldTooLarge {
            field: BoundedField::Identity,
            bytes: MAX_IDENTITY_BYTES + 1,
            max: MAX_IDENTITY_BYTES,
        })
    );
}

fn trace_of(traceparent: usize, tracestate: usize, baggage: usize) -> TraceContext {
    TraceContext {
        traceparent: "p".repeat(traceparent),
        tracestate: "s".repeat(tracestate),
        baggage: "b".repeat(baggage),
    }
}

fn refusal_of(trace: &TraceContext) -> Result<(), String> {
    trace_context(trace).map_err(|too_large| too_large.to_string())
}

#[test]
fn each_part_of_a_trace_context_is_held_to_its_own_bound() {
    assert_eq!(refusal_of(&trace_of(55, 512, 4096)), Ok(()));
    assert_eq!(
        refusal_of(&trace_of(56, 0, 0)),
        Err("the traceparent is 56 bytes, over the limit of 55 bytes".to_owned())
    );
    assert_eq!(
        refusal_of(&trace_of(0, 513, 0)),
        Err("the tracestate is 513 bytes, over the limit of 512 bytes".to_owned())
    );
    assert_eq!(
        refusal_of(&trace_of(0, 0, 4097)),
        Err("the baggage is 4097 bytes, over the limit of 4096 bytes".to_owned())
    );
}

#[test]
fn a_trace_context_that_totals_less_than_the_sum_of_the_bounds_is_refused_for_the_part_over() {
    assert_eq!(
        refusal_of(&trace_of(55, 4000, 100)),
        Err("the tracestate is 4000 bytes, over the limit of 512 bytes".to_owned())
    );
    assert_eq!(
        refusal_of(&trace_of(55, 0, 4600)),
        Err("the baggage is 4600 bytes, over the limit of 4096 bytes".to_owned())
    );
}

#[test]
fn the_refusal_says_the_field_and_both_sizes_and_carries_a_detail_code_of_its_own() {
    let refusal = Rejection::from(FieldTooLarge {
        field: BoundedField::Tenant,
        bytes: 300,
        max: 256,
    });

    assert_eq!(
        refusal.detail(),
        "the tenant is 300 bytes, over the limit of 256 bytes"
    );
    assert_eq!(refusal.detail_code(), "FIELD_TOO_LARGE");
    assert_eq!(refusal.reason(), RejectReason::InvalidArgument);
}

mod worst_case_frame {
    use std::collections::HashMap;

    use ostrel_config::{MetadataConfig, least_message_bytes};
    use ostrel_proto::frame_bounds::{
        MAX_IDEMPOTENCY_KEY_BYTES, MAX_TENANT_BYTES, MAX_TRACE_CONTEXT_BYTES, MAX_USER_TOKEN_BYTES,
    };
    use ostrel_proto::identifiers::MAX_OP_NAMES_BYTES;
    use ostrel_proto::ostrel::gateway::v1::{
        AttemptRef, CallHeader, ExchangePattern, Identity, InvokeClientFrame, SessionServerFrame,
        StreamLimits, invoke_client_frame, session_server_frame,
    };
    use prost::Message as _;
    use prost_types::{Duration, Timestamp};

    use super::*;

    const CAP: usize = 16 * 1024 * 1024;
    /// What the gRPC framing puts before every message.
    const GRPC_PREFIX_BYTES: usize = 5;
    const SEALED_PAYLOAD_OVERHEAD: usize = 3 + 255 + 12 + 16;

    fn floor() -> usize {
        usize::try_from(least_message_bytes(CAP as u64, &MetadataConfig::default()))
            .expect("the floor fits")
    }

    /// Custom metadata at the most the default allows, spread over as many entries as it allows so that each
    /// entry's tags and lengths count.
    fn metadata_at_its_bound() -> HashMap<String, String> {
        let config = MetadataConfig::default();
        let entries = config.max_entries as usize;
        let total = usize::try_from(config.max_total_bytes.bytes()).expect("a size");
        let per_entry = total / entries;
        let key = |index: usize| format!("x-ostrel-meta-{index:02}");
        let mut metadata: HashMap<String, String> = (0..entries)
            .map(|index| (key(index), "v".repeat(per_entry - key(index).len())))
            .collect();
        let used: usize = metadata.iter().map(|(k, v)| k.len() + v.len()).sum();
        metadata
            .get_mut(&key(0))
            .expect("the first entry")
            .push_str(&"v".repeat(total - used));
        metadata
    }

    fn identity_at_its_bound() -> Identity {
        use prost::Message as _;
        let filler = (0..MAX_IDENTITY_BYTES)
            .rev()
            .find(|filler| encoded_identity(&user_with_filler(*filler)) <= MAX_IDENTITY_BYTES)
            .expect("a filler fits");
        crate::admission::user_identity::user_identity(&user_with_filler(filler))
            .expect("the user has a subject")
    }

    fn the_trace_at_its_bound() -> TraceContext {
        TraceContext {
            traceparent: "p".repeat(55),
            tracestate: "s".repeat(512),
            baggage: "b".repeat(MAX_TRACE_CONTEXT_BYTES - 55 - 512),
        }
    }

    /// An op whose names total as many bytes as a frame may carry, spread over as many fields as the frame
    /// has for them.
    fn names_at_their_bound() -> (String, String, String, Vec<String>) {
        let parts = 11;
        let each = MAX_OP_NAMES_BYTES / parts;
        let name = || "n".repeat(each);
        (name(), name(), name(), (0..8).map(|_| name()).collect())
    }

    fn timestamp() -> Option<Timestamp> {
        Some(Timestamp {
            seconds: i64::MAX / 1000,
            nanos: 999_999_999,
        })
    }

    fn duration() -> Option<Duration> {
        Some(Duration {
            seconds: i64::MAX / 1000,
            nanos: 999_999_999,
        })
    }

    #[test]
    fn an_invocation_with_every_bounded_field_at_its_bound_and_a_payload_at_the_cap_fits_the_floor() {
        let (op, request_type, response_type, declared_errors) = names_at_their_bound();
        let invocation = ostrel_proto::ostrel::gateway::v1::Invocation {
            r#ref: Some(AttemptRef {
                call_id: format!("c_{}", "0".repeat(36)),
                branch: String::new(),
                attempt: u32::MAX,
            }),
            op,
            revision: u32::MAX,
            exchange_pattern: ExchangePattern::Channel as i32,
            deadline: timestamp(),
            attempt: u32::MAX,
            idempotency_key: "k".repeat(MAX_IDEMPOTENCY_KEY_BYTES),
            payload: Some(vec![0; CAP + SEALED_PAYLOAD_OVERHEAD]),
            metadata: metadata_at_its_bound(),
            trace: Some(the_trace_at_its_bound()),
            client: Some(Identity {
                id: "c".repeat(64),
                ..Identity::default()
            }),
            user: Some(identity_at_its_bound()),
            tenant: "t".repeat(MAX_TENANT_BYTES),
            forwarded_token: "j".repeat(MAX_USER_TOKEN_BYTES),
            initial_credits: u32::MAX,
            lease_expires_at: timestamp(),
            declared_errors,
            progress_interval: duration(),
            attempt_deadline: timestamp(),
            request_type,
            response_type,
            stream: Some(StreamLimits {
                window_items: u32::MAX,
                window_bytes: u64::MAX,
                max_item_bytes: u64::MAX,
                max_items: u64::MAX,
            }),
            reg_id: format!("r_{}", "0".repeat(36)),
            time_left: duration(),
            initial_credit_bytes: u64::MAX,
        };
        let frame = SessionServerFrame {
            frame: Some(session_server_frame::Frame::Invocation(invocation)),
        };

        assert!(
            frame.encoded_len() + GRPC_PREFIX_BYTES <= floor(),
            "the message is {} bytes and the floor is {}, over by {}",
            frame.encoded_len() + GRPC_PREFIX_BYTES,
            floor(),
            (frame.encoded_len() + GRPC_PREFIX_BYTES).saturating_sub(floor())
        );
    }

    #[test]
    fn a_call_header_with_every_bounded_field_at_its_bound_and_a_payload_at_the_cap_fits_the_floor() {
        let header = CallHeader {
            op: "o".repeat(MAX_OP_NAMES_BYTES / 2),
            payload: Some(vec![0; CAP]),
            on_behalf_of: "j".repeat(MAX_USER_TOKEN_BYTES),
            idempotency_key: "k".repeat(MAX_IDEMPOTENCY_KEY_BYTES),
            timeout: duration(),
            wait_for_responder: duration(),
            max_attempts: u32::MAX,
            target_group: "g".repeat(64),
            metadata: metadata_at_its_bound(),
            trace: Some(the_trace_at_its_bound()),
            initial_credits: u32::MAX,
            descriptor_hash: "h".repeat(64),
            client_request_id: "q".repeat(64),
            type_name: "t".repeat(MAX_OP_NAMES_BYTES / 2),
            initial_credit_bytes: u64::MAX,
        };
        let frame = InvokeClientFrame {
            frame: Some(invoke_client_frame::Frame::Header(header)),
        };

        assert!(
            frame.encoded_len() + GRPC_PREFIX_BYTES <= floor(),
            "the message is {} bytes and the floor is {}, over by {}",
            frame.encoded_len() + GRPC_PREFIX_BYTES,
            floor(),
            (frame.encoded_len() + GRPC_PREFIX_BYTES).saturating_sub(floor())
        );
    }
}
