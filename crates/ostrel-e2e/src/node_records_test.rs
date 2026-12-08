use super::*;

fn keys(keys: &[&str]) -> Vec<String> {
    keys.iter().map(|key| (*key).to_owned()).collect()
}

#[test]
fn a_node_record_is_a_key_that_ends_in_node_and_an_id() {
    let found = node_ids(&keys(&["e2e-1:node:n_b", "e2e-1:node:n_a", "e2e-1:nodes"]));

    assert_eq!(found, ["n_a", "n_b"]);
}

#[test]
fn a_record_without_a_prefix_is_a_node_record() {
    assert_eq!(node_ids(&keys(&["node:n_a"])), ["n_a"]);
}

#[test]
fn the_index_of_the_nodes_is_no_node_record() {
    assert_eq!(
        node_ids(&keys(&["e2e-1:nodes", "nodes"])),
        Vec::<String>::new()
    );
}

#[test]
fn a_key_that_goes_on_after_the_id_is_no_node_record() {
    assert_eq!(
        node_ids(&keys(&["e2e-1:node:n_a:extra", "e2e-1:call:node:n_a:x"])),
        Vec::<String>::new()
    );
}

#[test]
fn a_key_that_names_no_id_is_no_node_record() {
    assert_eq!(node_ids(&keys(&["e2e-1:node:"])), Vec::<String>::new());
}

#[test]
fn no_keys_are_no_nodes() {
    assert_eq!(node_ids(&[]), Vec::<String>::new());
}

#[test]
fn the_node_a_metric_names_is_the_node_of_the_text() {
    let text = "# TYPE ostrel_reaper_passes_total counter\n\
                ostrel_reaper_passes_total{kind=\"wait\",node=\"n_7\"} 3\n";

    assert_eq!(node_id_of(text), Some("n_7".to_owned()));
}

#[test]
fn a_text_with_no_node_label_names_no_node() {
    assert_eq!(node_id_of("ostrel_build_info{version=\"1\"} 1\n"), None);
    assert_eq!(node_id_of(""), None);
}

#[test]
fn the_fields_of_a_branch_are_named_by_its_group() {
    assert_eq!(branch_field("south", "state"), "br:south:state");
    assert_eq!(
        branch_field("south", "current_attempt"),
        "br:south:current_attempt"
    );
}

#[test]
fn a_branch_record_reads_the_state_and_the_attempt_the_backend_holds() {
    assert_eq!(
        branch_record("BACKOFF\n", "1\n"),
        Some(BranchRecord {
            state: "BACKOFF".to_owned(),
            attempts: 1
        })
    );
}

#[test]
fn a_branch_the_backend_holds_nothing_of_has_no_record() {
    assert_eq!(branch_record("", ""), None);
    assert_eq!(branch_record("\n", "1\n"), None);
}

#[test]
fn a_branch_that_has_begun_no_attempt_has_the_attempt_zero() {
    assert_eq!(
        branch_record("QUEUED\n", "\n"),
        Some(BranchRecord {
            state: "QUEUED".to_owned(),
            attempts: 0
        })
    );
}

#[test]
fn a_branch_whose_attempt_is_no_number_has_no_record() {
    assert_eq!(branch_record("RUNNING\n", "two\n"), None);
}
