use super::*;

fn lines(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

fn ended_line(session: &str) -> String {
    format!(
        r#"{{"level":"INFO","msg":"a session ended; no frame of it is handled any more","session_id":"{session}"}}"#
    )
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

#[test]
fn the_ids_of_the_sessions_that_ended_are_read_from_their_lines() {
    let log = vec![
        r#"{"level":"INFO","msg":"this node is ready"}"#.to_owned(),
        ended_line("s_1"),
        ended_line("s_2"),
    ];
    assert_eq!(ended_sessions(&log), set(&["s_1", "s_2"]));
    assert_eq!(ended_sessions(&[]), set(&[]));
}

#[test]
fn another_sessions_end_does_not_say_that_this_session_ended() {
    let log = vec![ended_line("s_2")];
    assert!(!has_ended(&log, "s_1"));
    assert!(!has_ended(&[], "s_1"));
}

#[test]
fn a_sessions_own_end_says_that_it_ended() {
    let log = vec![ended_line("s_2"), ended_line("s_1")];
    assert!(has_ended(&log, "s_1"));
}

#[test]
fn a_session_id_that_only_contains_another_is_not_it() {
    let log = vec![ended_line("s_10")];
    assert!(!has_ended(&log, "s_1"));
}

#[test]
fn the_one_registered_session_that_did_not_end_is_the_live_one() {
    let live = the_one_live_session(&set(&["s_1", "s_2"]), &set(&["s_1"]));
    assert_eq!(live, Ok(LiveSession("s_2".to_owned())));
}

#[test]
fn two_live_sessions_are_not_told_apart_and_are_listed() {
    let live = the_one_live_session(&set(&["s_1", "s_2", "s_3"]), &set(&["s_3"]));
    assert_eq!(live, Err(vec!["s_1".to_owned(), "s_2".to_owned()]));
}

#[test]
fn no_live_session_is_an_error_that_lists_none() {
    let live = the_one_live_session(&set(&["s_1"]), &set(&["s_1"]));
    assert_eq!(live, Err(Vec::new()));
    assert_eq!(the_one_live_session(&set(&[]), &set(&[])), Err(Vec::new()));
}

#[test]
fn the_lease_ends_of_one_call_are_picked_out_of_a_scored_listing() {
    let listing = lines(&[
        "c_1|blue",
        "1796793824200011",
        "c_2|blue",
        "1796794424200011",
        "c_1|green",
        "1796793000000000",
    ]);
    assert_eq!(
        lease_ends_of("c_1", &listing),
        vec![1_796_793_824_200_011, 1_796_793_000_000_000]
    );
    assert_eq!(lease_ends_of("c_3", &listing), Vec::<u64>::new());
}

#[test]
fn an_attempt_lease_ending_at_the_floor_or_later_is_rebound() {
    assert!(rebound(&[1_000], 1_000, 1));
    assert!(rebound(&[1_001], 1_000, 1));
}

#[test]
fn an_attempt_lease_ending_before_the_floor_is_not_rebound() {
    assert!(!rebound(&[999], 1_000, 1));
}

#[test]
fn no_lease_listed_is_not_rebound() {
    assert!(!rebound(&[], 1_000, 1));
}

#[test]
fn every_wanted_attempt_must_have_a_rebound_lease() {
    assert!(!rebound(&[1_000, 999], 1_000, 2));
    assert!(rebound(&[1_000, 1_200, 999], 1_000, 2));
}

#[test]
fn the_lease_of_a_dead_attempt_of_the_same_call_does_not_stand_for_a_survivors() {
    assert!(!rebound(&[999, 500], 1_000, 1));
}

#[test]
fn the_floor_of_a_jump_is_the_clock_before_it_and_the_step_and_the_lease_ttl() {
    assert_eq!(rebind_floor(1_000_000, 400, 600), 1_001_000);
}

#[test]
fn a_lease_rebound_before_the_jump_is_under_the_floor_whenever_the_scenario_moved_the_clock_since() {
    let clock_before = 1_000_000;
    let (step, ttl) = (400, 600);
    let floor = rebind_floor(clock_before, step, ttl);
    let rebound_before_the_jump = clock_before + ttl;
    let rebound_just_after_the_jump = clock_before + step + ttl;

    assert!(!rebound(&[rebound_before_the_jump], floor, 1));
    assert!(rebound(&[rebound_just_after_the_jump], floor, 1));
}

#[test]
fn the_floor_saturates_instead_of_wrapping() {
    assert_eq!(rebind_floor(u64::MAX - 1, 400, 600), u64::MAX);
}
