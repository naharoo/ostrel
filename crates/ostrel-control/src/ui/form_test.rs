use super::*;

#[test]
fn pairs_are_split_and_decoded() {
    assert_eq!(
        pairs("a=1&b=two%20words&c=a%2Bb+c&d="),
        vec![
            ("a".to_owned(), "1".to_owned()),
            ("b".to_owned(), "two words".to_owned()),
            ("c".to_owned(), "a+b c".to_owned()),
            ("d".to_owned(), String::new()),
        ]
    );
}

#[test]
fn a_name_without_a_value_has_an_empty_one_and_empty_pairs_are_skipped() {
    assert_eq!(
        pairs("flag&&x=1&"),
        vec![
            ("flag".to_owned(), String::new()),
            ("x".to_owned(), "1".to_owned())
        ]
    );
    assert_eq!(pairs(""), Vec::<(String, String)>::new());
}

#[test]
fn a_broken_escape_is_kept_as_written() {
    assert_eq!(
        pairs("a=%zz&b=%4&c=%+4"),
        vec![
            ("a".to_owned(), "%zz".to_owned()),
            ("b".to_owned(), "%4".to_owned()),
            ("c".to_owned(), "% 4".to_owned()),
        ]
    );
}

#[test]
fn bytes_that_are_not_utf8_are_replaced_and_never_panic() {
    assert_eq!(
        pairs("a=%ff"),
        vec![("a".to_owned(), "\u{fffd}".to_owned())]
    );
}

#[test]
fn the_first_pair_of_a_name_is_the_one_read() {
    let all = pairs("a=1&a=2");

    assert_eq!(first(&all, "a"), Some("1"));
    assert_eq!(first(&all, "b"), None);
}

#[test]
fn encoding_keeps_unreserved_characters_and_escapes_the_rest() {
    assert_eq!(
        encode("/ui/calls?state=RUNNING&op=a.b~c-d_e"),
        "%2Fui%2Fcalls%3Fstate%3DRUNNING%26op%3Da.b~c-d_e"
    );
    assert_eq!(encode("é "), "%C3%A9%20");
}

#[test]
fn what_is_encoded_decodes_to_itself() {
    let text = "/ui/calls?state=RUNNING&op=a b+c%é";

    assert_eq!(
        first(&pairs(&format!("x={}", encode(text))), "x"),
        Some(text)
    );
}

#[test]
fn a_path_segment_decodes_escapes_and_keeps_a_plus() {
    assert_eq!(
        decode_segment("acme.orders.v1.Orders%2FCreate"),
        "acme.orders.v1.Orders/Create"
    );
    assert_eq!(decode_segment("a+b%20c"), "a+b c");
}
