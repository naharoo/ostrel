use super::chosen;

#[test]
fn a_name_without_a_star_is_chosen_only_by_itself() {
    assert!(chosen("reattach_after_loss", "reattach_after_loss"));
    assert!(!chosen("reattach", "reattach_after_loss"));
    assert!(!chosen("reattach_after_loss", "reattach"));
}

#[test]
fn a_star_stands_for_any_run_of_characters_including_none() {
    assert!(chosen("caller_*", "caller_moved"));
    assert!(chosen("*_moved", "caller_moved"));
    assert!(chosen("c*d", "cd"));
    assert!(chosen("*", "anything"));
    assert!(!chosen("caller_*", "responder_moved"));
}

#[test]
fn what_a_regular_expression_reserves_is_taken_literally() {
    assert!(chosen("a.b", "a.b"));
    assert!(!chosen("a.b", "axb"));
    assert!(chosen("a(b)+", "a(b)+"));
}
