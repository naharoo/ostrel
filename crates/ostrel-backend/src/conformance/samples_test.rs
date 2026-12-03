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
