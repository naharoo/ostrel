use super::*;

fn ts(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).unwrap()
}

#[test]
fn a_free_lease_is_granted_and_a_live_one_names_its_holder() {
    let mut sampler = SamplerState::default();
    let (first, second) = (NodeId::generate(), NodeId::generate());

    assert_eq!(sampler.acquire(first, ts(0), ts(10)), SamplerLease::Held);
    assert_eq!(
        sampler.acquire(second, ts(9), ts(19)),
        SamplerLease::HeldBy(first)
    );
}

#[test]
fn a_lease_is_free_at_the_instant_it_ends() {
    let mut sampler = SamplerState::default();
    let (first, second) = (NodeId::generate(), NodeId::generate());
    sampler.acquire(first, ts(0), ts(10));

    assert_eq!(sampler.acquire(second, ts(10), ts(20)), SamplerLease::Held);
    assert_eq!(
        sampler.acquire(first, ts(11), ts(21)),
        SamplerLease::HeldBy(second)
    );
}

#[test]
fn the_holder_renews_to_the_end_it_names() {
    let mut sampler = SamplerState::default();
    let (first, second) = (NodeId::generate(), NodeId::generate());
    sampler.acquire(first, ts(0), ts(10));

    assert_eq!(sampler.acquire(first, ts(5), ts(30)), SamplerLease::Held);
    assert_eq!(
        sampler.acquire(second, ts(29), ts(39)),
        SamplerLease::HeldBy(first)
    );
}

#[test]
fn only_the_holder_releases() {
    let mut sampler = SamplerState::default();
    let (first, second) = (NodeId::generate(), NodeId::generate());
    sampler.acquire(first, ts(0), ts(10));

    sampler.release(&second);
    assert_eq!(
        sampler.acquire(second, ts(1), ts(11)),
        SamplerLease::HeldBy(first)
    );
    sampler.release(&first);
    assert_eq!(sampler.acquire(second, ts(1), ts(11)), SamplerLease::Held);
}
