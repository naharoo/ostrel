use super::*;

#[test]
fn a_revision_write_carries_its_content_as_the_descriptor_set_and_encodes_it_in_its_hash() {
    let orders = package("acme.orders.v1");

    let write = revision_write(&orders, "ab");

    assert_eq!(write.package, orders);
    assert_eq!(write.descriptor_set, Bytes::from_static(b"ab"));
    assert_eq!(
        write.content_hash.as_str(),
        "sha256:6162000000000000000000000000000000000000000000000000000000000000"
    );
}

#[test]
fn a_content_of_a_digest_length_fills_the_hash() {
    let content = "abcdefghijklmnopqrstuvwxyz012345";

    let write = revision_write(&package("acme.orders.v1"), content);

    assert_eq!(
        write.content_hash.as_str(),
        "sha256:6162636465666768696a6b6c6d6e6f707172737475767778797a303132333435"
    );
}

#[test]
#[should_panic(expected = "is longer than a digest")]
fn a_content_longer_than_a_digest_cannot_be_encoded() {
    revision_write(
        &package("acme.orders.v1"),
        "abcdefghijklmnopqrstuvwxyz0123456",
    );
}

#[test]
fn sample_sequences_and_revision_numbers_have_the_given_numbers() {
    assert_eq!(seq(3).get(), 3);
    assert_eq!(rev(2).get(), 2);
}

#[test]
fn equal_contents_have_equal_content_hashes_and_different_ones_differ() {
    let orders = package("acme.orders.v1");

    assert_eq!(
        revision_write(&orders, "one").content_hash,
        revision_write(&orders, "one").content_hash
    );
    assert_ne!(
        revision_write(&orders, "one").content_hash,
        revision_write(&orders, "two").content_hash
    );
}

#[test]
fn every_sample_registration_has_its_own_reg_id() {
    let session = session("s1");
    let node_id = NodeId::generate();
    let ops = [op("acme.orders.v1.Orders/Create")];

    let first = registration(&session, node_id, &group("default"), &ops);
    let second = registration(&session, node_id, &group("default"), &ops);

    assert_ne!(first.reg_id, second.reg_id);
    assert_eq!(first.lease_ttl, LEASE_TTL);
    assert_eq!(first.capacity, CAPACITY);
}

#[test]
fn later_moves_a_time_forward_by_whole_microseconds() {
    let at = Ts::try_from(10).unwrap();

    assert_eq!(
        later(at, Duration::from_millis(2)),
        Ts::try_from(2_010).unwrap()
    );
}

#[test]
fn sample_nodes_start_at_the_conformance_start() {
    let info = node("1.0.0");

    assert_eq!(info.started_at, conformance_start());
    assert_eq!(info.version, "1.0.0");
}

#[test]
fn a_sample_cursor_has_the_given_text() {
    assert_eq!(cursor("after-1").as_str(), "after-1");
}

#[test]
fn a_sample_call_is_a_unicast_at_most_once_request_response_call_whose_record_names_it() {
    let create = op("acme.orders.v1.Orders/Create");
    let admitted_at = conformance_start();

    let call = new_call(&create, admitted_at);

    assert_eq!(call.op, create);
    assert_eq!(call.record.call_id, call.call_id.to_string());
    assert_eq!(call.record.op_id, "acme.orders.v1.Orders/Create");
    assert_eq!(call.record.contract, "acme.orders.v1");
    assert_eq!(call.record.revision, 1);
    assert_eq!(
        call.record.exchange_pattern,
        i32::from(ExchangePattern::RequestResponse)
    );
    let policy = call.record.policy.clone().unwrap();
    assert_eq!(policy.dispatch, i32::from(Dispatch::Unicast));
    assert_eq!(policy.delivery, i32::from(Delivery::AtMostOnce));
    assert_eq!(policy.timeout_ms, 60_000);
    assert_eq!(policy.attempt_timeout_ms, None);
    assert_eq!(policy.progress_interval_ms, None);
    assert_eq!(call.timeout, CALL_TIMEOUT);
    assert_eq!(call.dispatch_grace, DISPATCH_GRACE);
    assert_eq!(call.dedup, None);
    assert_eq!(call.quotas, Vec::new());
    assert_eq!(call.record.idempotency_key, "");
}

#[test]
fn every_sample_call_has_its_own_id_request_and_trace() {
    let create = op("acme.orders.v1.Orders/Create");

    let first = new_call(&create, conformance_start());
    let second = new_call(&create, conformance_start());

    assert_ne!(first.call_id, second.call_id);
    assert_ne!(first.record.request, second.record.request);
    assert_ne!(first.record.metadata, second.record.metadata);
    assert_ne!(first.record.forward, second.record.forward);
    assert_ne!(first.record.trace, second.record.trace);
}

#[test]
fn a_sample_dispatch_is_the_first_attempt_of_a_unicast_call_into_one_group() {
    let at = conformance_start();

    let spec = dispatch_to(&group("default"), at);

    assert_eq!(
        spec,
        DispatchSpec {
            prefer: None,
            target: Target::Group {
                span_id: attempt_span_id(),
                branch: Branch::Unicast,
                group: group("default"),
            },
            attempt: AttemptNumber::FIRST,
            queue_expires_at: at,
            avoid_session: None,
            collect: None,
        }
    );
}

#[test]
fn a_sample_claim_is_by_the_registrations_own_session_and_node() {
    let r = registration(
        &session("s1"),
        NodeId::generate(),
        &group("default"),
        &[op("acme.orders.v1.Orders/Create")],
    );

    let claim = claim_request(&r, "claim-1", 3);

    assert_eq!(
        claim,
        ClaimRequest {
            claim_id: ClaimId::try_from("claim-1").unwrap(),
            reg_id: r.reg_id,
            session_id: r.session_id.clone(),
            node_id: r.node_id,
            max: 3,
            lease_ttl: ATTEMPT_LEASE_TTL,
            continuation: None,
        }
    );
}

#[test]
fn a_sample_attempt_is_of_the_unicast_branch() {
    let call_id = CallId::generate();

    let attempt = unicast_attempt(call_id, 2);

    assert_eq!(attempt.call_id, call_id);
    assert_eq!(attempt.branch, Branch::Unicast);
    assert_eq!(attempt.attempt.get(), 2);
}

#[test]
fn subjects_lists_each_claimed_entry_by_kind_and_subject() {
    let call_id = CallId::generate();
    let entry = Expired::new(
        crate::types::ExpiryId::try_from("e-1").unwrap(),
        ExpiryKind::CallDeadline,
        ExpirySubject::Call(call_id),
    )
    .unwrap();

    assert_eq!(
        subjects(&[entry]),
        vec![(ExpiryKind::CallDeadline, ExpirySubject::Call(call_id))]
    );
}

#[test]
fn earlier_moves_a_time_back_by_whole_microseconds() {
    let at = Ts::try_from(2_010).unwrap();

    assert_eq!(
        earlier(at, Duration::from_millis(2)),
        Ts::try_from(10).unwrap()
    );
}

#[test]
fn a_sample_span_id_is_the_same_for_a_seed_and_differs_for_another() {
    assert_eq!(span_id("one"), span_id("one"));
    assert_ne!(span_id("one"), span_id("two"));
}

#[test]
fn every_sample_call_has_its_own_span_id() {
    let at = conformance_start();
    let create = op("acme.orders.v1.Orders/Create");

    assert_ne!(new_call(&create, at).span_id, new_call(&create, at).span_id);
}

#[test]
fn a_sample_call_is_admitted_at_the_time_it_was_made_for() {
    let at = conformance_start();
    let call = new_call(&op("acme.orders.v1.Orders/Create"), at);

    assert_eq!(call.admitted_at(), at);
    assert_eq!(call.deadline(), later(at, CALL_TIMEOUT));
}

#[test]
#[should_panic(expected = "was not made by new_call")]
fn a_call_that_no_sample_made_has_no_admission_time() {
    let mut call = new_call(&op("acme.orders.v1.Orders/Create"), conformance_start());
    call.call_id = CallId::generate();

    let _ = call.admitted_at();
}

#[test]
fn a_sample_call_is_admitted_at_the_time_its_admission_answered_once_that_is_stamped() {
    let call = new_call(&op("acme.orders.v1.Orders/Create"), conformance_start());
    let stamped = later(conformance_start(), Duration::from_secs(600));

    admitted_at_stamp(call.call_id, stamped);

    assert_eq!(call.admitted_at(), stamped);
    assert_eq!(call.deadline(), later(stamped, CALL_TIMEOUT));
}

#[test]
fn a_shard_whose_clock_is_ahead_of_the_test_clock_is_set_by_the_time_the_test_clock_reads_for_it() {
    let call = new_call(&op("acme.orders.v1.Orders/Create"), conformance_start());
    let ahead = Duration::from_mins(20);
    admitted_at_stamp(call.call_id, later(conformance_start(), ahead));
    let shard_time = later(conformance_start(), Duration::from_hours(1));

    assert_eq!(
        call.test_time_at(shard_time),
        later(conformance_start(), Duration::from_mins(40))
    );
    assert_eq!(
        call.shard_time_at(call.test_time_at(shard_time)),
        shard_time
    );
}

#[test]
fn a_shard_on_the_test_clock_leaves_every_time_as_it_is() {
    let call = new_call(&op("acme.orders.v1.Orders/Create"), conformance_start());
    admitted_at_stamp(call.call_id, conformance_start());
    let at = later(conformance_start(), Duration::from_secs(5));

    assert_eq!((call.test_time_at(at), call.shard_time_at(at)), (at, at));
}

#[test]
#[should_panic(expected = "was not made by new_call")]
fn a_call_that_no_sample_made_has_no_shard_offset() {
    let mut call = new_call(&op("acme.orders.v1.Orders/Create"), conformance_start());
    call.call_id = CallId::generate();

    let _ = call.test_time_at(conformance_start());
}

#[test]
fn a_call_no_sample_made_is_left_alone_by_a_stamp() {
    let unknown = CallId::generate();

    admitted_at_stamp(unknown, conformance_start());

    assert!(
        intended_admissions()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&unknown)
            .is_none()
    );
}
