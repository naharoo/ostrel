use serde_json::json;

use super::*;

fn object(members: Vec<(&str, Node)>) -> Node {
    Node::Object(
        members
            .into_iter()
            .map(|(key, member)| (key.to_owned(), member))
            .collect(),
    )
}

fn scalar(value: Value) -> Node {
    Node::Scalar(value)
}

fn rendered(node: &Node) -> String {
    let mut out = Vec::new();
    write_sorted(node, &mut out).unwrap();
    String::from_utf8(out).unwrap()
}

#[test]
fn object_keys_are_sorted_at_every_depth_by_their_bytes() {
    let node = object(vec![
        (
            "b",
            object(vec![
                ("z", scalar(json!(1))),
                (
                    "a",
                    Node::Array(vec![object(vec![
                        ("y", scalar(json!(true))),
                        ("x", scalar(Value::Null)),
                    ])]),
                ),
            ]),
        ),
        ("B", scalar(json!(2))),
        ("a", scalar(json!("text"))),
    ]);
    assert_eq!(
        rendered(&node),
        r#"{"B":2,"a":"text","b":{"a":[{"x":null,"y":true}],"z":1}}"#
    );
}

#[test]
fn array_order_is_kept() {
    let node = Node::Array(vec![scalar(json!(3)), scalar(json!(1)), scalar(json!(2))]);
    assert_eq!(rendered(&node), "[3,1,2]");
}

#[test]
fn strings_are_escaped_as_json() {
    let node = object(vec![("k\"ey", scalar(json!("line\nbreak \\ \"quote\" é")))]);
    assert_eq!(
        rendered(&node),
        "{\"k\\\"ey\":\"line\\nbreak \\\\ \\\"quote\\\" é\"}"
    );
}

#[test]
fn empty_containers_are_written_without_whitespace() {
    let node = object(vec![
        ("b", Node::Array(Vec::new())),
        ("a", object(Vec::new())),
    ]);
    assert_eq!(rendered(&node), r#"{"a":{},"b":[]}"#);
}

#[test]
fn a_float_keeps_its_fraction() {
    let node = object(vec![
        ("ratio", scalar(json!(1.0))),
        ("half", scalar(json!(0.5))),
    ]);
    assert_eq!(rendered(&node), r#"{"half":0.5,"ratio":1.0}"#);
}

#[test]
fn a_document_from_a_value_keeps_every_member() {
    let node = Node::from(json!({"a": [1, {"b": null}], "c": "d"}));
    assert_eq!(rendered(&node), r#"{"a":[1,{"b":null}],"c":"d"}"#);
}
