use super::*;

#[test]
fn every_behaviour_reads_back_from_the_order_id_that_scripts_it() {
    for behaviour in [
        Behaviour::Answer,
        Behaviour::Sleep(Duration::from_millis(1_500)),
        Behaviour::Hang,
        Behaviour::AfterCancelled("after".to_owned()),
        Behaviour::Gate("first".to_owned()),
        Behaviour::Panic("secret-marker".to_owned()),
    ] {
        assert_eq!(Behaviour::of(&behaviour.order_id("o-1")), behaviour);
    }
}

#[test]
fn an_order_id_that_scripts_nothing_is_answered_at_once() {
    assert_eq!(Behaviour::of("o-1"), Behaviour::Answer);
}

#[test]
fn a_sleep_with_no_number_of_milliseconds_is_answered_at_once() {
    assert_eq!(Behaviour::of("sleep:soon:o-1"), Behaviour::Answer);
}

#[test]
fn the_tag_of_an_order_id_is_kept_whole() {
    assert_eq!(
        Behaviour::Gate("g".to_owned()).order_id("a:b"),
        "gate:g:a:b"
    );
}
