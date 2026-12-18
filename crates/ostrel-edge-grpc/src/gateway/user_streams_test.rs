use ostrel_auth::cel::{AttributeValue, Attributes};

use super::*;

fn user(issuer: &str, subject: &str) -> Attributes {
    [
        (
            "issuer".to_owned(),
            AttributeValue::String(issuer.to_owned()),
        ),
        (
            "subject".to_owned(),
            AttributeValue::String(subject.to_owned()),
        ),
    ]
    .into_iter()
    .collect()
}

#[test]
fn a_user_holds_streams_up_to_the_cap() {
    let streams = UserStreams::new(2);
    let ada = user("idp", "ada");

    let first = streams.open(&ada).expect("one under the cap");
    let second = streams.open(&ada).expect("at the cap");

    assert!(first.is_some() && second.is_some());
    assert_eq!(streams.users_holding_streams(), 1);
}

#[test]
fn a_user_at_the_cap_is_refused_a_stream_and_told_the_cap() {
    let streams = UserStreams::new(2);
    let ada = user("idp", "ada");
    let _held = [streams.open(&ada), streams.open(&ada)];

    let refused = streams.open(&ada).expect_err("one over the cap");

    assert_eq!(refused, UserStreamsFull { cap: 2 });
    assert_eq!(
        refused.to_string(),
        "the user holds 2 streams on this listener, the most it allows"
    );
}

#[test]
fn a_refused_stream_counts_for_nothing_and_a_released_one_gives_its_place_back() {
    let streams = UserStreams::new(2);
    let ada = user("idp", "ada");
    let first = streams.open(&ada).expect("under the cap");
    let _second = streams.open(&ada).expect("at the cap");
    streams.open(&ada).expect_err("over the cap");

    drop(first);

    streams
        .open(&ada)
        .expect("the released place is free again")
        .expect("a user holds a slot");
    streams
        .open(&ada)
        .expect_err("and only the one place: the refusal counted for nothing");
}

#[test]
fn the_cap_is_for_each_user_and_a_subject_of_another_issuer_is_another_user() {
    let streams = UserStreams::new(1);
    let _ada = streams.open(&user("idp", "ada")).expect("ada's place");

    streams
        .open(&user("idp", "grace"))
        .expect("another user has a place of its own");
    streams
        .open(&user("other-idp", "ada"))
        .expect("the same subject at another issuer is another user");
    streams
        .open(&user("idp", "ada"))
        .expect_err("ada holds her place");
}

#[test]
fn a_caller_with_no_user_holds_no_stream_and_is_never_refused() {
    let streams = UserStreams::new(0);

    let slot = streams
        .open(&Attributes::default())
        .expect("a caller with no user is not counted");

    assert!(slot.is_none());
    assert_eq!(streams.users_holding_streams(), 0);
}

#[test]
fn a_cap_of_nothing_refuses_every_user() {
    let streams = UserStreams::new(0);

    let refused = streams.open(&user("idp", "ada")).expect_err("no place at all");

    assert_eq!(refused, UserStreamsFull { cap: 0 });
    assert_eq!(streams.users_holding_streams(), 0);
}

#[test]
fn a_user_whose_streams_all_ended_is_forgotten() {
    let streams = UserStreams::new(3);
    let held = [
        streams.open(&user("idp", "ada")),
        streams.open(&user("idp", "grace")),
    ];
    assert_eq!(streams.users_holding_streams(), 2);

    drop(held);

    assert_eq!(streams.users_holding_streams(), 0);
}

#[test]
fn streams_unbounded_refuse_nobody() {
    let streams = UserStreams::unbounded();
    let ada = user("idp", "ada");

    let held: Vec<_> = (0..1000).map(|_| streams.open(&ada)).collect();

    assert!(held.iter().all(Result::is_ok));
}
