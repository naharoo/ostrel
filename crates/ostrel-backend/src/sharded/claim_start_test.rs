use std::collections::BTreeSet;

use super::*;

fn claim(text: &str) -> ClaimId {
    ClaimId::try_from(text).unwrap()
}

fn shards(count: u16) -> ShardCount {
    ShardCount::new(count).unwrap()
}

#[test]
fn a_claim_starts_at_the_shard_its_sha256_names() {
    for (id, of_four, of_three) in [
        ("claim-a", 2, 0),
        ("claim-b", 0, 1),
        ("claim-c", 1, 2),
        ("claim-d", 1, 1),
    ] {
        assert_eq!(
            start_shard(&claim(id), shards(4)),
            ShardIndex::new(of_four),
            "{id} of 4"
        );
        assert_eq!(
            start_shard(&claim(id), shards(3)),
            ShardIndex::new(of_three),
            "{id} of 3"
        );
    }
}

#[test]
fn a_claim_of_one_shard_starts_at_it() {
    assert_eq!(
        start_shard(&claim("claim-a"), shards(1)),
        ShardIndex::new(0)
    );
}

#[test]
fn a_claim_sent_again_starts_where_it_started() {
    assert_eq!(
        start_shard(&claim("claim-a"), shards(4)),
        start_shard(&claim("claim-a"), shards(4))
    );
}

#[test]
fn the_claims_of_a_thousand_ids_start_at_every_shard() {
    let started: BTreeSet<_> = (0..1000)
        .map(|number| start_shard(&claim(&format!("claim-{number}")), shards(4)))
        .collect();
    assert_eq!(started.len(), 4);
}
