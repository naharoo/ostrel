use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Barrier;

use axum::extract::ConnectInfo;
use axum::http::Extensions;
use ostrel_auth::cel::{AttributeValue, Attributes, ClientIdentity};
use ostrel_core::admission::caller::Caller;

use super::*;

fn caller(client: &str, user: &[(&str, &str)]) -> Caller {
    Caller {
        client: ClientIdentity {
            id: client.to_owned(),
            labels: std::collections::BTreeMap::new(),
        },
        user: user
            .iter()
            .map(|(name, value)| {
                (
                    (*name).to_owned(),
                    AttributeValue::String((*value).to_owned()),
                )
            })
            .collect::<Attributes>(),
        tenant: String::new(),
        anonymous: false,
    }
}

fn address(last: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(10, 0, 0, last))
}

fn party(name: &str) -> EventStreamParty {
    EventStreamParty::of(&caller(name, &[]), true, None)
}

#[test]
fn a_party_gets_slots_up_to_the_cap_and_none_beyond_it() {
    let slots = EventStreamSlots::new(2);

    let first = slots.open(party("a"));
    let second = slots.open(party("a"));
    let third = slots.open(party("a"));

    assert!(first.is_some());
    assert!(second.is_some());
    assert!(third.is_none());
}

#[test]
fn a_cap_of_one_gives_one_slot_and_a_cap_of_none_gives_none() {
    let one = EventStreamSlots::new(1);
    let only = one.open(party("a"));
    assert!(only.is_some());
    assert!(one.open(party("a")).is_none());

    let none = EventStreamSlots::new(0);
    assert!(none.open(party("a")).is_none());
}

#[test]
fn a_slot_that_is_dropped_is_free_for_its_party_again() {
    let slots = EventStreamSlots::new(1);
    let held = slots.open(party("a"));
    assert!(slots.open(party("a")).is_none());

    drop(held);

    assert!(slots.open(party("a")).is_some());
}

#[test]
fn the_slots_of_one_party_are_no_slots_of_another() {
    let slots = EventStreamSlots::new(1);

    let a = slots.open(party("a"));
    let b = slots.open(party("b"));

    assert!(a.is_some());
    assert!(b.is_some());
    assert!(slots.open(party("a")).is_none());
    assert!(slots.open(party("b")).is_none());
}

#[test]
fn a_party_that_holds_no_slot_is_not_remembered() {
    let slots = EventStreamSlots::new(2);
    let first = slots.open(party("a"));
    let second = slots.open(party("a"));
    assert_eq!(slots.parties_holding_slots(), 1);

    drop(first);
    assert_eq!(slots.parties_holding_slots(), 1);
    drop(second);

    assert_eq!(slots.parties_holding_slots(), 0);
}

#[test]
fn a_refused_open_holds_nothing() {
    let slots = EventStreamSlots::new(1);
    let held = slots.open(party("a"));

    assert!(slots.open(party("a")).is_none());
    drop(held);

    let again = slots.open(party("a"));
    assert!(again.is_some());
    assert_eq!(slots.parties_holding_slots(), 1);
}

#[test]
fn parties_that_open_together_never_hold_more_than_the_cap() {
    const CAP: usize = 3;
    const OPENERS: usize = 16;
    let slots = EventStreamSlots::new(CAP);
    let together = Barrier::new(OPENERS);

    let opened: Vec<Option<EventStreamSlot>> = std::thread::scope(|scope| {
        let openers: Vec<_> = (0..OPENERS)
            .map(|_| {
                scope.spawn(|| {
                    together.wait();
                    slots.open(party("a"))
                })
            })
            .collect();
        openers
            .into_iter()
            .map(|opener| opener.join().expect("an opener ends"))
            .collect()
    });

    assert_eq!(opened.iter().flatten().count(), CAP);
}

#[test]
fn a_user_is_told_by_its_issuer_and_its_subject() {
    let ann = caller("c", &[("issuer", "https://idp"), ("subject", "ann")]);
    let ann_again = caller("other", &[("issuer", "https://idp"), ("subject", "ann")]);
    let ann_elsewhere = caller("c", &[("issuer", "https://other"), ("subject", "ann")]);
    let bob = caller("c", &[("issuer", "https://idp"), ("subject", "bob")]);

    let of = |caller: &Caller| EventStreamParty::of(caller, true, Some(address(1)));

    assert_eq!(of(&ann), of(&ann_again));
    assert_ne!(of(&ann), of(&ann_elsewhere));
    assert_ne!(of(&ann), of(&bob));
}

#[test]
fn a_user_whose_subject_is_the_id_of_a_client_is_not_that_client() {
    let user = caller(
        "c",
        &[("issuer", "https://idp"), ("subject", "legacy-batch")],
    );
    let client = caller("legacy-batch", &[]);

    assert_ne!(
        EventStreamParty::of(&user, true, None),
        EventStreamParty::of(&client, true, None)
    );
}

#[test]
fn a_user_with_no_issuer_is_still_a_user_and_a_subject_is_not_split_at_a_bar() {
    let no_issuer = caller("c", &[("subject", "a|b")]);
    let issuer_a = caller("c", &[("issuer", "a"), ("subject", "b")]);

    assert_ne!(
        EventStreamParty::of(&no_issuer, true, None),
        EventStreamParty::of(&issuer_a, true, None)
    );
    assert_eq!(
        EventStreamParty::of(&no_issuer, true, Some(address(1))),
        EventStreamParty::of(&no_issuer, true, Some(address(2)))
    );
}

#[test]
fn a_client_with_no_user_is_told_by_its_id_whatever_the_address_it_comes_from() {
    let client = caller("legacy-batch", &[]);
    let other = caller("partner", &[]);

    assert_eq!(
        EventStreamParty::of(&client, true, Some(address(1))),
        EventStreamParty::of(&client, true, Some(address(2)))
    );
    assert_ne!(
        EventStreamParty::of(&client, true, Some(address(1))),
        EventStreamParty::of(&other, true, Some(address(1)))
    );
}

#[test]
fn a_caller_that_sent_no_client_token_and_has_no_user_is_told_by_the_address_it_comes_from() {
    let tokenless = caller("anonymous-client", &[]);

    assert_eq!(
        EventStreamParty::of(&tokenless, false, Some(address(1))),
        EventStreamParty::of(
            &caller("another-tokenless-client", &[]),
            false,
            Some(address(1))
        )
    );
    assert_ne!(
        EventStreamParty::of(&tokenless, false, Some(address(1))),
        EventStreamParty::of(&tokenless, false, Some(address(2)))
    );
    assert_ne!(
        EventStreamParty::of(&tokenless, false, Some(address(1))),
        EventStreamParty::of(&tokenless, true, Some(address(1)))
    );
}

#[test]
fn a_caller_with_no_credentials_and_no_known_address_is_one_party_of_the_unknown() {
    let tokenless = caller("anonymous-client", &[]);

    assert_eq!(
        EventStreamParty::of(&tokenless, false, None),
        EventStreamParty::of(&caller("other", &[]), false, None)
    );
    assert_ne!(
        EventStreamParty::of(&tokenless, false, None),
        EventStreamParty::of(&tokenless, false, Some(address(1)))
    );
}

#[test]
fn the_address_of_a_connection_is_read_from_the_extensions_of_its_request() {
    let mut extensions = Extensions::new();
    assert_eq!(peer_ip(&extensions), None);

    extensions.insert(ConnectInfo(SocketAddr::from(([10, 0, 0, 9], 40_000))));

    assert_eq!(peer_ip(&extensions), Some(address(9)));
}
