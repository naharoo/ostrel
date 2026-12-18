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

#[test]
fn an_identity_counts_the_name_and_the_value_of_each_attribute() {
    let at_bound = attributes(&[("subject", text(MAX_IDENTITY_BYTES - "subject".len()))]);
    assert_eq!(identity(&at_bound), Ok(()));

    let over = attributes(&[("subject", text(MAX_IDENTITY_BYTES - "subject".len() + 1))]);
    assert_eq!(
        identity(&over),
        Err(FieldTooLarge {
            field: BoundedField::Identity,
            bytes: MAX_IDENTITY_BYTES + 1,
            max: MAX_IDENTITY_BYTES,
        })
    );
}

#[test]
fn an_identity_counts_every_value_of_a_list_and_the_width_of_a_number_and_a_flag() {
    let list = AttributeValue::StringList(vec!["ab".to_owned(), "cde".to_owned()]);
    let counted = attributes(&[
        ("roles", list),
        ("age", AttributeValue::Int(7)),
        ("admin", AttributeValue::Bool(true)),
    ]);

    assert_eq!(identity_bytes(&counted), 5 + 5 + 3 + 8 + 5 + 1);
}

#[test]
fn a_trace_context_counts_its_three_fields() {
    let at_bound = TraceContext {
        traceparent: "p".repeat(55),
        tracestate: "s".repeat(512),
        baggage: "b".repeat(MAX_TRACE_CONTEXT_BYTES - 55 - 512),
    };
    assert_eq!(trace_context(&at_bound), Ok(()));

    let over = TraceContext {
        baggage: "b".repeat(MAX_TRACE_CONTEXT_BYTES - 55 - 512 + 1),
        ..at_bound
    };
    assert_eq!(
        trace_context(&over),
        Err(FieldTooLarge {
            field: BoundedField::TraceContext,
            bytes: MAX_TRACE_CONTEXT_BYTES + 1,
            max: MAX_TRACE_CONTEXT_BYTES,
        })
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
