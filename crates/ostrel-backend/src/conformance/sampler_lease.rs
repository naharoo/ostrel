use std::time::Duration;

use ostrel_gateway_proto::identifiers::NodeId;

use super::dedup::concurrently;
use super::{BackendFactory, ConformanceError, ConformanceFixture};
use crate::types::SamplerLease;
use crate::{Backend, BackendError};

const TTL: Duration = Duration::from_secs(10);
const MICRO: Duration = Duration::from_micros(1);

pub async fn f388_the_sampler_lease_is_granted_when_free_and_never_taken_from_a_live_holder<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let first = NodeId::generate();
    let second = NodeId::generate();

    assert_eq!(
        backend.acquire_sampler(&first, TTL).await?,
        SamplerLease::Held,
        "a free lease is granted"
    );
    assert_eq!(
        backend.acquire_sampler(&second, TTL).await?,
        SamplerLease::HeldBy(first),
        "a live lease is not taken from its holder and names the holder"
    );
    fixture.clock().advance(TTL.saturating_sub(MICRO))?;
    assert_eq!(
        backend.acquire_sampler(&second, TTL).await?,
        SamplerLease::HeldBy(first),
        "a microsecond before its end the lease is still the holder's"
    );
    Ok(())
}

pub async fn f389_a_holder_that_acquires_again_renews_its_lease_from_now_for_the_ttl_it_names<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let holder = NodeId::generate();
    let other = NodeId::generate();
    assert_eq!(
        backend.acquire_sampler(&holder, TTL).await?,
        SamplerLease::Held
    );

    fixture
        .clock()
        .advance(TTL.saturating_sub(Duration::from_secs(2)))?;
    assert_eq!(
        backend.acquire_sampler(&holder, TTL).await?,
        SamplerLease::Held,
        "the holder renews before the end"
    );
    fixture.clock().advance(Duration::from_secs(4))?;
    assert_eq!(
        backend.acquire_sampler(&other, TTL).await?,
        SamplerLease::HeldBy(holder),
        "the renewed lease outlives the first one's end"
    );

    let longer = TTL * 3;
    assert_eq!(
        backend.acquire_sampler(&holder, longer).await?,
        SamplerLease::Held
    );
    fixture.clock().advance(longer.saturating_sub(MICRO))?;
    assert_eq!(
        backend.acquire_sampler(&other, TTL).await?,
        SamplerLease::HeldBy(holder),
        "a renewal sets the ttl it names, which may be longer"
    );
    fixture.clock().advance(MICRO)?;
    assert_eq!(
        backend.acquire_sampler(&other, TTL).await?,
        SamplerLease::Held,
        "and the lease ends at that renewal's end"
    );
    Ok(())
}

pub async fn f390_a_sampler_lease_passes_on_exactly_when_its_ttl_has_passed<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let crashed = NodeId::generate();
    let successor = NodeId::generate();
    assert_eq!(
        backend.acquire_sampler(&crashed, TTL).await?,
        SamplerLease::Held
    );

    fixture.clock().advance(TTL)?;
    assert_eq!(
        backend.acquire_sampler(&successor, TTL).await?,
        SamplerLease::Held,
        "at the instant the ttl has passed the lease is free, without any sweep"
    );
    assert_eq!(
        backend.acquire_sampler(&crashed, TTL).await?,
        SamplerLease::HeldBy(successor),
        "the node that lost it finds it held by its successor and does not take it back"
    );
    Ok(())
}

pub async fn f391_a_release_passes_the_lease_on_at_once_and_a_release_by_a_non_holder_changes_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let holder = NodeId::generate();
    let other = NodeId::generate();

    backend.release_sampler(&holder).await?;
    assert_eq!(
        backend.acquire_sampler(&holder, TTL).await?,
        SamplerLease::Held,
        "a release of a free lease changes nothing"
    );
    backend.release_sampler(&other).await?;
    assert_eq!(
        backend.acquire_sampler(&other, TTL).await?,
        SamplerLease::HeldBy(holder),
        "a release by a node that does not hold the lease changes nothing"
    );

    backend.release_sampler(&holder).await?;
    assert_eq!(
        backend.acquire_sampler(&other, TTL).await?,
        SamplerLease::Held,
        "a release passes the lease on at once, with no time passed"
    );
    backend.release_sampler(&holder).await?;
    assert_eq!(
        backend.acquire_sampler(&holder, TTL).await?,
        SamplerLease::HeldBy(other),
        "a node that released and was succeeded cannot release its successor's lease"
    );
    Ok(())
}

pub async fn f392_nodes_racing_for_the_sampler_lease_get_exactly_one_holder<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let nodes: Vec<NodeId> = (0..20).map(|_| NodeId::generate()).collect();

    let answers = concurrently(
        nodes
            .iter()
            .map(|node| backend.acquire_sampler(node, TTL))
            .collect(),
    )
    .await;

    let mut holders = Vec::new();
    let mut named = Vec::new();
    for (node, answer) in nodes.iter().zip(answers) {
        match answer? {
            SamplerLease::Held => holders.push(*node),
            SamplerLease::HeldBy(holder) => named.push(holder),
        }
    }
    assert_eq!(
        holders.len(),
        1,
        "exactly one node holds the lease: {holders:?}"
    );
    let holder = holders.first().copied().ok_or(ConformanceError::Setup {
        what: "a node that holds the lease",
    })?;
    assert_eq!(
        named,
        vec![holder; nodes.len().saturating_sub(1)],
        "every other node is told who holds it"
    );
    Ok(())
}

pub async fn f393_a_sampler_ttl_the_backend_cannot_represent_is_invalid_and_changes_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let holder = NodeId::generate();
    let other = NodeId::generate();
    assert_eq!(
        backend.acquire_sampler(&holder, TTL).await?,
        SamplerLease::Held
    );

    for ttl in [Duration::ZERO, Duration::from_nanos(1_500), Duration::MAX] {
        for node in [&holder, &other] {
            let refused = backend.acquire_sampler(node, ttl).await;
            assert!(
                matches!(refused, Err(BackendError::Invalid { .. })),
                "a ttl of {ttl:?} is invalid: {refused:?}"
            );
        }
    }
    fixture.clock().advance(TTL.saturating_sub(MICRO))?;
    assert_eq!(
        backend.acquire_sampler(&other, TTL).await?,
        SamplerLease::HeldBy(holder),
        "a refused request leaves the lease as it was"
    );
    fixture.clock().advance(MICRO)?;
    assert_eq!(
        backend.acquire_sampler(&other, TTL).await?,
        SamplerLease::Held,
        "and its end where it was"
    );
    Ok(())
}
