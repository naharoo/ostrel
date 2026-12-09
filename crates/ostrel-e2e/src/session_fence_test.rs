use super::*;

fn lines(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

#[test]
fn only_the_lines_where_a_session_ended_are_counted() {
    let log = lines(&[
        r#"{"level":"INFO","msg":"this node is ready"}"#,
        r#"{"level":"INFO","msg":"a session ended; no frame of it is handled any more","session_id":"s_1"}"#,
        r#"{"level":"INFO","msg":"a session ended; no frame of it is handled any more","session_id":"s_2"}"#,
    ]);
    assert_eq!(sessions_ended(&log), 2);
    assert_eq!(sessions_ended(&[]), 0);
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
