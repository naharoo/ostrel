use std::time::Duration;

use ostrel_gateway_proto::canonical_descriptor_set::ContentHashError;
use ostrel_gateway_proto::identifiers::GroupNameError;

use super::*;

const OP: &str = "acme.orders.v1.Orders/Create";

fn op() -> OpId {
    OP.parse().expect("the test's own op id")
}

fn create() -> Call {
    Call::of(op(), b"the request".to_vec())
}

fn metadata_name(name: &str) -> MetadataName {
    name.parse().expect("the test's own metadata name")
}

fn timeout(seconds: u64) -> CallTimeout {
    CallTimeout::try_from(Duration::from_secs(seconds)).expect("the test's own timeout is positive")
}

#[test]
fn a_call_carries_its_op_and_its_request_in_the_header() {
    let call = create();

    assert_eq!(call.op(), &op());
    let header = call.header();
    assert_eq!(header.op, OP);
    assert_eq!(header.payload, Some(b"the request".to_vec()));
}

#[test]
fn a_call_that_tightens_nothing_leaves_every_option_to_the_op_policy() {
    let header = create().header();

    assert_eq!(header.on_behalf_of, "");
    assert_eq!(header.idempotency_key, "");
    assert_eq!(header.timeout, None);
    assert_eq!(header.wait_for_responder, None);
    assert_eq!(header.max_attempts, 0);
    assert_eq!(header.target_group, "");
    assert!(header.metadata.is_empty());
    assert_eq!(header.trace, None);
    assert_eq!(header.initial_credits, 0);
    assert_eq!(header.initial_credit_bytes, 0);
    assert_eq!(header.descriptor_hash, "");
    assert_eq!(header.type_name, "");
}

#[test]
fn a_call_carries_the_idempotency_key_its_caller_gave_it() {
    let header = create().idempotency_key("order-7".to_owned()).header();

    assert_eq!(header.idempotency_key, "order-7");
}

#[test]
fn the_last_idempotency_key_given_to_a_call_is_the_one_it_carries() {
    let header = create()
        .idempotency_key("order-7".to_owned())
        .idempotency_key("order-8".to_owned())
        .header();

    assert_eq!(header.idempotency_key, "order-8");
}

#[test]
fn every_call_names_a_client_request_id_of_its_own() {
    let one = create();
    let another = create();

    assert_ne!(one.client_request_id(), another.client_request_id());
    let named = *one.client_request_id();
    assert_eq!(one.header().client_request_id, named.to_string());
}

#[test]
fn a_call_made_on_behalf_of_a_user_carries_that_user_s_token() -> Result<(), UserTokenError> {
    let call = create().on_behalf_of("header.body.signature".parse()?);

    assert_eq!(call.header().on_behalf_of, "header.body.signature");
    Ok(())
}

#[test]
fn a_call_that_tightens_its_timeout_carries_it() {
    let call = create().timeout(timeout(10));

    assert_eq!(
        call.header().timeout,
        Some(prost_types::Duration {
            seconds: 10,
            nanos: 0
        })
    );
}

#[test]
fn a_targeted_call_names_the_group_it_goes_to() -> Result<(), GroupNameError> {
    let call = create().target_group("billing".parse()?);

    assert_eq!(call.header().target_group, "billing");
    Ok(())
}

#[test]
fn the_metadata_of_a_call_reaches_its_header() {
    let call = create()
        .metadata(metadata_name("x-ostrel-meta-region"), "eu".to_owned())
        .metadata(metadata_name("x-acme-tier"), "gold".to_owned());

    let metadata = call.header().metadata;
    assert_eq!(metadata.len(), 2);
    assert_eq!(
        metadata.get("x-ostrel-meta-region").map(String::as_str),
        Some("eu")
    );
    assert_eq!(
        metadata.get("x-acme-tier").map(String::as_str),
        Some("gold")
    );
}

#[test]
fn metadata_set_twice_under_one_name_carries_the_value_set_last() {
    let call = create()
        .metadata(metadata_name("x-acme-tier"), "silver".to_owned())
        .metadata(metadata_name("x-acme-tier"), "gold".to_owned());

    assert_eq!(
        call.header()
            .metadata
            .get("x-acme-tier")
            .map(String::as_str),
        Some("gold")
    );
}

#[test]
fn a_call_of_a_generated_stub_names_its_request_type_and_the_contract_it_was_compiled_from()
-> Result<(), ContentHashError> {
    let hash: ContentHash =
        "sha256:0000000000000000000000000000000000000000000000000000000000000000".parse()?;
    let call = create()
        .request_type("acme.orders.v1.CreateOrderRequest".to_owned())
        .compiled_from(hash.clone());

    let header = call.header();
    assert_eq!(header.type_name, "acme.orders.v1.CreateOrderRequest");
    assert_eq!(header.descriptor_hash, hash.to_string());
    Ok(())
}

#[test]
fn a_timeout_of_no_time_at_all_is_rejected() {
    assert_eq!(
        CallTimeout::try_from(Duration::ZERO),
        Err(CallTimeoutError::NotPositive)
    );
}

#[test]
fn a_timeout_longer_than_a_protobuf_duration_is_rejected() {
    assert_eq!(
        CallTimeout::try_from(Duration::MAX),
        Err(CallTimeoutError::NotADuration)
    );
}

#[test]
fn a_user_token_that_is_nothing_is_rejected() {
    assert_eq!("".parse::<UserToken>(), Err(UserTokenError::Empty));
}

#[test]
fn a_user_token_with_whitespace_in_it_is_rejected() {
    assert_eq!(
        "header.body signature".parse::<UserToken>(),
        Err(UserTokenError::ContainsWhitespace)
    );
    assert_eq!(
        "header.body.signature\n".parse::<UserToken>(),
        Err(UserTokenError::ContainsWhitespace)
    );
}

#[test]
fn a_user_token_never_prints_itself() -> Result<(), UserTokenError> {
    let token: UserToken = "header.body.signature".parse()?;

    assert_eq!(format!("{token:?}"), "UserToken(<redacted>)");
    Ok(())
}

#[test]
fn a_call_never_prints_the_user_token_it_carries() -> Result<(), UserTokenError> {
    let call = create().on_behalf_of("header.body.signature".parse()?);

    assert!(
        !format!("{call:?}").contains("signature"),
        "a call that printed its user token was {call:?}"
    );
    Ok(())
}

#[test]
fn a_metadata_name_that_is_nothing_is_rejected() {
    assert_eq!("".parse::<MetadataName>(), Err(MetadataNameError::Empty));
}

#[test]
fn a_metadata_name_that_is_not_lowercase_is_rejected() {
    assert_eq!(
        "X-Acme-Tier".parse::<MetadataName>(),
        Err(MetadataNameError::NotLowercase)
    );
}

#[test]
fn a_metadata_name_with_a_character_no_header_name_may_carry_is_rejected() {
    assert_eq!(
        "x acme".parse::<MetadataName>(),
        Err(MetadataNameError::IllegalCharacter { character: ' ' })
    );
    assert_eq!(
        "x:acme".parse::<MetadataName>(),
        Err(MetadataNameError::IllegalCharacter { character: ':' })
    );
}

#[test]
fn the_metadata_names_ostrel_reserves_for_itself_are_rejected() {
    for reserved in [
        "authorization",
        "traceparent",
        "tracestate",
        "baggage",
        "ostrel-sdk",
        "ostrel-capabilities",
        "grpc-timeout",
    ] {
        assert_eq!(
            reserved.parse::<MetadataName>(),
            Err(MetadataNameError::Reserved),
            "{reserved} is reserved"
        );
    }
}

#[test]
fn a_metadata_name_a_caller_may_choose_is_accepted() -> Result<(), MetadataNameError> {
    for allowed in ["x-ostrel-meta-region", "x-acme-tier", "acme.tier", "x_acme"] {
        assert_eq!(allowed.parse::<MetadataName>()?.as_str(), allowed);
    }
    Ok(())
}

#[test]
fn a_cancel_reason_is_at_most_two_hundred_and_fifty_six_characters() -> Result<(), CancelReasonError>
{
    assert_eq!(
        CancelReason::try_from("é".repeat(256))?
            .as_str()
            .chars()
            .count(),
        256
    );
    assert_eq!(
        CancelReason::try_from("é".repeat(257)),
        Err(CancelReasonError::TooLong { characters: 257 })
    );
    Ok(())
}

#[test]
fn a_cancel_reason_may_say_nothing() -> Result<(), CancelReasonError> {
    assert_eq!(CancelReason::try_from(String::new())?.as_str(), "");
    Ok(())
}

#[test]
fn a_metadata_name_reads_back_the_text_it_was_parsed_from() -> Result<(), MetadataNameError> {
    assert_eq!(metadata_name("x-acme-tier").to_string(), "x-acme-tier");
    assert_eq!(
        "x-acme-tier".parse::<MetadataName>()?.as_str(),
        "x-acme-tier"
    );
    Ok(())
}

#[test]
fn a_cancel_reason_reads_back_the_text_it_was_parsed_from() -> Result<(), CancelReasonError> {
    assert_eq!(
        CancelReason::try_from("the user aborted".to_owned())?.to_string(),
        "the user aborted"
    );
    Ok(())
}

#[test]
fn a_call_that_names_no_key_sends_an_empty_one() {
    assert_eq!(create().header().idempotency_key, "");
}

#[test]
fn a_key_the_caller_names_is_the_key_of_the_header() {
    let header = create().idempotency_key("order-17".to_owned()).header();

    assert_eq!(header.idempotency_key, "order-17");
}

#[test]
fn a_call_generates_a_version_four_uuid_for_a_key_the_caller_did_not_name() {
    let header = create().generating_a_missing_key().header();

    let key = Uuid::parse_str(&header.idempotency_key).expect("the generated key is a uuid");
    assert_eq!(key.get_version_num(), 4);
    assert_eq!(
        header.idempotency_key,
        key.as_hyphenated().to_string(),
        "in its hyphenated form"
    );
}

#[test]
fn a_call_keeps_the_key_the_caller_named_instead_of_generating_one() {
    let header = create()
        .idempotency_key("order-17".to_owned())
        .generating_a_missing_key()
        .header();

    assert_eq!(header.idempotency_key, "order-17");
}

#[test]
fn a_key_the_caller_named_after_the_generation_replaces_the_generated_one() {
    let header = create()
        .generating_a_missing_key()
        .idempotency_key("order-17".to_owned())
        .header();

    assert_eq!(header.idempotency_key, "order-17");
}

#[test]
fn every_header_of_one_call_carries_the_key_generated_once_for_it() {
    let call = create().generating_a_missing_key();

    let first = call.clone().header().idempotency_key;
    let second = call.header().idempotency_key;

    assert_eq!(first, second);
    assert_ne!(first, "");
}

#[test]
fn a_generated_key_is_a_version_four_uuid_made_of_the_draw() {
    let header = create()
        .generating_a_missing_key_from([
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
            0xee, 0xff,
        ])
        .header();

    assert_eq!(
        header.idempotency_key,
        "00112233-4455-4677-8899-aabbccddeeff"
    );
}

#[test]
fn two_draws_generate_two_keys() {
    let first = create().generating_a_missing_key_from([1; 16]).header();
    let second = create().generating_a_missing_key_from([2; 16]).header();

    assert_eq!(
        first.idempotency_key,
        "01010101-0101-4101-8101-010101010101"
    );
    assert_eq!(
        second.idempotency_key,
        "02020202-0202-4202-8202-020202020202"
    );
}

#[test]
fn a_call_whose_caller_named_an_empty_key_says_so_and_one_that_named_none_does_not() {
    assert!(create().idempotency_key(String::new()).names_an_empty_key());
    assert!(!create().names_an_empty_key());
    assert!(!create().generating_a_missing_key().names_an_empty_key());
    assert!(
        !create()
            .idempotency_key("order-17".to_owned())
            .names_an_empty_key()
    );
}

#[test]
fn a_call_whose_caller_named_an_empty_key_generates_none_for_it() {
    let call = create()
        .idempotency_key(String::new())
        .generating_a_missing_key();

    assert!(call.names_an_empty_key());
}

#[test]
fn a_call_is_keyed_only_by_the_contracts_statement_that_the_op_deduplicates_on_its_key() {
    let named = || create().idempotency_key("order-17".to_owned());
    assert!(!create().is_keyed());
    assert!(!named().is_keyed(), "a named key alone is not keyed");
    assert!(named().deduplicating_on_its_key().is_keyed());
    assert!(
        !create().deduplicating_on_its_key().is_keyed(),
        "the marking holds only with a key"
    );
    assert!(
        !create()
            .idempotency_key(String::new())
            .deduplicating_on_its_key()
            .is_keyed()
    );
    assert!(create().generating_a_missing_key().is_keyed());
    assert!(create().keyed_by_its_request().is_keyed());
}

#[test]
fn an_opening_call_carries_no_payload_while_one_with_an_empty_request_carries_an_empty_one() {
    assert_eq!(Call::opening(op()).header().payload, None);
    assert_eq!(
        Call::of(op(), Vec::new()).header().payload,
        Some(Vec::new()),
        "an empty request is a payload of no bytes, which a stream-request reads as an empty first item"
    );
}

#[test]
fn a_first_item_is_the_payload_of_the_header_whatever_it_holds() {
    assert_eq!(
        Call::opening(op())
            .first_item(b"first".to_vec())
            .header()
            .payload,
        Some(b"first".to_vec())
    );
    assert_eq!(
        Call::opening(op()).first_item(Vec::new()).header().payload,
        Some(Vec::new())
    );
}
