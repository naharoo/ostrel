use super::*;

fn pairs(text: &[(&str, &str)]) -> Vec<(String, String)> {
    text.iter()
        .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
        .collect()
}

#[test]
fn the_first_page_has_no_previous_and_has_next_when_the_answer_has_a_cursor() {
    let pager = Pager::of(&pairs(&[("state", "RUNNING")]), Some("k2"), "/ui/calls");

    assert_eq!(pager.previous, None);
    assert_eq!(
        pager.next.as_deref(),
        Some("/ui/calls?state=RUNNING&cursor=k2&prev=")
    );
}

#[test]
fn the_last_page_has_no_next() {
    let pager = Pager::of(&pairs(&[("cursor", "k2"), ("prev", "")]), None, "/ui/calls");

    assert_eq!(pager.next, None);
}

#[test]
fn a_page_after_the_first_remembers_the_cursors_visited_and_previous_returns_through_them() {
    let second = Pager::of(
        &pairs(&[("cursor", "k2"), ("prev", "")]),
        Some("k3"),
        "/ui/calls",
    );
    let third = Pager::of(
        &pairs(&[("cursor", "k3"), ("prev", "k2")]),
        Some("k4"),
        "/ui/calls",
    );

    assert_eq!(second.next.as_deref(), Some("/ui/calls?cursor=k3&prev=k2"));
    assert_eq!(second.previous.as_deref(), Some("/ui/calls"));
    assert_eq!(third.previous.as_deref(), Some("/ui/calls?cursor=k2&prev="));
    assert_eq!(
        third.next.as_deref(),
        Some("/ui/calls?cursor=k4&prev=k2%2Ck3")
    );
}

#[test]
fn the_filters_of_the_page_are_kept_and_encoded() {
    let pager = Pager::of(
        &pairs(&[("op", "a.b/C"), ("tenant", "x y")]),
        Some("k2"),
        "/ui/calls",
    );

    assert_eq!(
        pager.next.as_deref(),
        Some("/ui/calls?op=a.b%2FC&tenant=x%20y&cursor=k2&prev=")
    );
}

#[test]
fn a_previous_that_leaves_no_filter_is_the_bare_path() {
    let pager = Pager::of(&pairs(&[("cursor", "k2")]), None, "/ui/calls");

    assert_eq!(pager.previous.as_deref(), Some("/ui/calls"));
}
