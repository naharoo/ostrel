use serde_json::{Value, json};

use super::{Captures, Pattern, PatternError, SubstitutionError, substitute};

#[expect(
    clippy::needless_pass_by_value,
    reason = "the helpers take the json! literal a test writes inline"
)]
fn parsed(pattern: Value) -> Pattern {
    Pattern::parse(&pattern).unwrap()
}

fn mismatch_of(pattern: Value, actual: &Value) -> String {
    let mut captures = Captures::new();
    parsed(pattern)
        .matches(actual, &mut captures)
        .unwrap_err()
        .to_string()
}

fn matched(pattern: Value, actual: &Value, captures: &mut Captures) {
    parsed(pattern).matches(actual, captures).unwrap();
}

#[test]
fn a_literal_matches_an_equal_value_and_names_the_difference_otherwise() {
    let mut captures = Captures::new();
    matched(json!("a"), &json!("a"), &mut captures);
    matched(json!(3), &json!(3), &mut captures);
    matched(json!(true), &json!(true), &mut captures);
    matched(json!(null), &json!(null), &mut captures);
    assert_eq!(
        mismatch_of(json!("a"), &json!("b")),
        "at `$`: expected \"a\", got \"b\""
    );
    assert_eq!(
        mismatch_of(json!(3), &json!("3")),
        "at `$`: expected 3, got \"3\""
    );
}

#[test]
fn an_object_pattern_names_the_fields_it_cares_about_and_ignores_the_others() {
    let actual = json!({"header": {"op": "acme/Create", "timeout": "30s"}, "extra": 1});
    let mut captures = Captures::new();
    matched(
        json!({"header": {"op": "acme/Create"}}),
        &actual,
        &mut captures,
    );
    assert_eq!(
        mismatch_of(json!({"header": {"op": "acme/Other"}}), &actual),
        "at `header.op`: expected \"acme/Other\", got \"acme/Create\""
    );
}

#[test]
fn a_field_the_value_lacks_is_a_mismatch_that_says_it_is_missing() {
    assert_eq!(
        mismatch_of(json!({"header": {"op": "x"}}), &json!({"header": {}})),
        "at `header.op`: expected \"x\", the field is missing"
    );
}

#[test]
fn an_array_pattern_matches_element_by_element_and_in_full() {
    let mut captures = Captures::new();
    matched(json!([1, "$second"]), &json!([1, 2]), &mut captures);
    assert_eq!(captures.get("second"), Some(&json!(2)));
    assert_eq!(
        mismatch_of(json!({"items": [1, 2]}), &json!({"items": [1, 2, 3]})),
        "at `items`: expected 2 elements, got 3"
    );
    assert_eq!(
        mismatch_of(json!({"items": [1, 2]}), &json!({"items": [1, 9]})),
        "at `items[1]`: expected 2, got 9"
    );
}

#[test]
fn a_dollar_name_binds_the_first_value_and_requires_the_same_later() {
    let mut captures = Captures::new();
    matched(
        json!({"call_id": "$id"}),
        &json!({"call_id": "c-1"}),
        &mut captures,
    );
    assert_eq!(captures.get("id"), Some(&json!("c-1")));
    matched(
        json!({"call_id": "$id"}),
        &json!({"call_id": "c-1"}),
        &mut captures,
    );
    let mut again = captures.clone();
    let mismatch = parsed(json!({"call_id": "$id"}))
        .matches(&json!({"call_id": "c-2"}), &mut again)
        .unwrap_err();
    assert_eq!(
        mismatch.to_string(),
        "at `call_id`: expected the value of $id (\"c-1\"), got \"c-2\""
    );
    assert_eq!(again, captures);
}

#[test]
fn the_same_name_twice_in_one_pattern_must_bind_one_value() {
    let mut captures = Captures::new();
    parsed(json!(["$k", "$k"]))
        .matches(&json!(["a", "a"]), &mut captures)
        .unwrap();
    let mut other = Captures::new();
    let mismatch = parsed(json!(["$k", "$k"]))
        .matches(&json!(["a", "b"]), &mut other)
        .unwrap_err();
    assert_eq!(
        mismatch.to_string(),
        "at `[1]`: expected the value of $k (\"a\"), got \"b\""
    );
}

#[test]
fn a_pattern_that_fails_binds_nothing_even_for_the_fields_before_the_failure() {
    let mut captures = Captures::new();
    let failed =
        parsed(json!({"a": "$first", "b": 2})).matches(&json!({"a": 1, "b": 3}), &mut captures);
    assert!(failed.is_err());
    assert_eq!(captures, Captures::new());
}

#[test]
fn any_matches_every_value_that_is_there_and_nothing_that_is_not() {
    let mut captures = Captures::new();
    matched(
        json!({"a": {"$any": true}}),
        &json!({"a": 0}),
        &mut captures,
    );
    matched(
        json!({"a": {"$any": true}}),
        &json!({"a": null}),
        &mut captures,
    );
    assert_eq!(
        mismatch_of(json!({"a": {"$any": true}}), &json!({})),
        "at `a`: expected a value, the field is missing"
    );
}

#[test]
fn absent_matches_a_missing_field_and_nothing_else() {
    let mut captures = Captures::new();
    matched(json!({"a": {"$absent": true}}), &json!({}), &mut captures);
    assert_eq!(
        mismatch_of(json!({"a": {"$absent": true}}), &json!({"a": 1})),
        "at `a`: expected the field to be absent, got 1"
    );
}

#[test]
fn uuid_matches_a_hyphenated_uuid_only() {
    let mut captures = Captures::new();
    matched(
        json!({"$uuid": true}),
        &json!("67e55044-10b1-426f-9247-bb680e5fe0c8"),
        &mut captures,
    );
    assert_eq!(
        mismatch_of(json!({"$uuid": true}), &json!("nope")),
        "at `$`: expected a UUID, got \"nope\""
    );
    assert_eq!(
        mismatch_of(json!({"$uuid": true}), &json!(7)),
        "at `$`: expected a UUID, got 7"
    );
}

#[test]
fn regex_matches_a_string_somewhere_in_it_and_names_the_expression_otherwise() {
    let mut captures = Captures::new();
    matched(
        json!({"$regex": "^ostrel-[a-z]+/\\d+\\.\\d+\\.\\d+$"}),
        &json!("ostrel-rust/0.1.0"),
        &mut captures,
    );
    assert_eq!(
        mismatch_of(json!({"$regex": "^ostrel-"}), &json!("x-ostrel-rust")),
        "at `$`: expected a string matching /^ostrel-/, got \"x-ostrel-rust\""
    );
    assert_eq!(
        mismatch_of(json!({"$regex": "^1$"}), &json!(1)),
        "at `$`: expected a string matching /^1$/, got 1"
    );
}

#[test]
fn lacks_matches_a_string_that_does_not_contain_the_text_and_names_the_text_otherwise() {
    let mut captures = Captures::new();
    matched(
        json!({"$lacks": "secret"}),
        &json!("the handler failed"),
        &mut captures,
    );
    matched(json!({"$lacks": "secret"}), &json!(""), &mut captures);
    assert_eq!(
        mismatch_of(
            json!({"$lacks": "secret"}),
            &json!("it knew the secret all along")
        ),
        "at `$`: expected a string without \"secret\", got \"it knew the secret all along\""
    );
    assert_eq!(
        mismatch_of(json!({"$lacks": "secret"}), &json!(7)),
        "at `$`: expected a string without \"secret\", got 7"
    );
}

#[test]
fn lacks_takes_a_string_and_nothing_else() {
    let error = Pattern::parse(&json!({"a": {"$lacks": 3}})).unwrap_err();
    assert!(
        matches!(&error, PatternError::BadOperand { path, name, .. } if path == "a" && name == "$lacks"),
        "{error:?}"
    );
}

#[test]
fn a_regex_that_does_not_compile_is_refused_when_the_pattern_is_parsed() {
    let error = Pattern::parse(&json!({"a": {"$regex": "("}})).unwrap_err();
    assert!(
        matches!(&error, PatternError::BadRegex { path, .. } if path == "a"),
        "{error:?}"
    );
}

#[test]
fn an_operator_nobody_defined_is_refused_when_the_pattern_is_parsed() {
    assert_eq!(
        Pattern::parse(&json!({"a": {"$bogus": 1}})).unwrap_err(),
        PatternError::UnknownOperator {
            path: "a".to_owned(),
            name: "$bogus".to_owned()
        }
    );
}

#[test]
fn an_operator_beside_another_key_is_refused_when_the_pattern_is_parsed() {
    assert_eq!(
        Pattern::parse(&json!({"$any": true, "b": 1})).unwrap_err(),
        PatternError::OperatorBesideKeys {
            path: "$".to_owned()
        }
    );
}

#[test]
fn a_relation_compares_durations_exactly_not_as_strings() {
    let mut captures = Captures::new();
    matched(json!({"$le": "30s"}), &json!("9.5s"), &mut captures);
    matched(json!({"$le": "30s"}), &json!("30s"), &mut captures);
    matched(
        json!({"$lt": "30s"}),
        &json!("29.999999999s"),
        &mut captures,
    );
    matched(json!({"$ge": "1s"}), &json!("1.000000001s"), &mut captures);
    matched(json!({"$gt": "1s"}), &json!("1.000000001s"), &mut captures);
    matched(json!({"$eq": "1.5s"}), &json!("1.500s"), &mut captures);
    matched(json!({"$ne": "1.5s"}), &json!("1.501s"), &mut captures);
    assert_eq!(
        mismatch_of(json!({"$le": "30s"}), &json!("30.000000001s")),
        "at `$`: expected a value <= \"30s\", got \"30.000000001s\""
    );
    assert_eq!(
        mismatch_of(json!({"$lt": "30s"}), &json!("30s")),
        "at `$`: expected a value < \"30s\", got \"30s\""
    );
}

#[test]
fn a_relation_reads_a_64_bit_number_as_the_string_the_json_mapping_writes_it_as() {
    let mut captures = Captures::new();
    matched(json!({"$eq": 3}), &json!("3"), &mut captures);
    matched(
        json!({"$eq": "9223372036854775807"}),
        &json!("9223372036854775807"),
        &mut captures,
    );
    matched(json!({"$gt": 2}), &json!(3), &mut captures);
    assert_eq!(
        mismatch_of(
            json!({"$eq": "9223372036854775807"}),
            &json!("9223372036854775806")
        ),
        "at `$`: expected a value == \"9223372036854775807\", got \"9223372036854775806\""
    );
}

#[test]
fn a_relation_refuses_to_compare_a_duration_with_a_count() {
    assert_eq!(
        mismatch_of(json!({"$le": 3}), &json!("30s")),
        "at `$`: cannot compare 3 with \"30s\""
    );
}

#[test]
fn a_relation_against_a_capture_reads_what_the_capture_bound() {
    let mut captures = Captures::new();
    matched(
        json!({"first": "$remaining"}),
        &json!({"first": "26s"}),
        &mut captures,
    );
    matched(
        json!({"timeout": {"$le": "$remaining"}}),
        &json!({"timeout": "25s"}),
        &mut captures,
    );
    assert_eq!(
        mismatch_of(json!({"$le": "$remaining"}), &json!("25s")),
        "at `$`: the capture $remaining is not bound"
    );
    let mismatch = parsed(json!({"timeout": {"$le": "$remaining"}}))
        .matches(&json!({"timeout": "27s"}), &mut captures)
        .unwrap_err();
    assert_eq!(
        mismatch.to_string(),
        "at `timeout`: expected a value <= \"26s\", got \"27s\""
    );
}

#[test]
fn one_of_lists_the_values_that_are_allowed() {
    let mut captures = Captures::new();
    matched(json!({"$one_of": ["a", "b"]}), &json!("b"), &mut captures);
    assert_eq!(
        mismatch_of(json!({"$one_of": ["a", "b"]}), &json!("c")),
        "at `$`: expected one of [\"a\",\"b\"], got \"c\""
    );
}

#[test]
fn csv_set_reads_a_comma_separated_header_as_a_set() {
    let mut captures = Captures::new();
    matched(
        json!({"$csv_set": ["attach", "cancel_by_key", "moved", "progress"]}),
        &json!("progress,attach, moved,cancel_by_key"),
        &mut captures,
    );
    assert_eq!(
        mismatch_of(json!({"$csv_set": ["a", "b"]}), &json!("a,c")),
        "at `$`: expected the set {a,b}, got \"a,c\""
    );
    assert_eq!(
        mismatch_of(json!({"$csv_set": ["a", "b"]}), &json!("a,b,b")),
        "at `$`: expected the set {a,b}, got \"a,b,b\""
    );
}

#[test]
fn csv_superset_requires_the_listed_entries_and_allows_more() {
    let mut captures = Captures::new();
    matched(
        json!({"$csv_superset": ["a"]}),
        &json!("b,a"),
        &mut captures,
    );
    assert_eq!(
        mismatch_of(json!({"$csv_superset": ["a", "z"]}), &json!("a,b")),
        "at `$`: expected at least {a,z}, got \"a,b\""
    );
}

#[test]
fn exact_requires_exactly_the_keys_of_a_map() {
    let mut captures = Captures::new();
    matched(
        json!({"$exact": {"zone": "eu", "tier": "$t"}}),
        &json!({"tier": "gold", "zone": "eu"}),
        &mut captures,
    );
    assert_eq!(captures.get("t"), Some(&json!("gold")));
    assert_eq!(
        mismatch_of(
            json!({"$exact": {"zone": "eu"}}),
            &json!({"zone": "eu", "x": "1"})
        ),
        "at `$`: expected exactly the keys [zone], got [x, zone]"
    );
}

#[test]
fn each_and_len_say_what_every_element_and_how_many_elements() {
    let mut captures = Captures::new();
    matched(
        json!({"$each": {"ok": true}}),
        &json!([{"ok": true}, {"ok": true, "x": 1}]),
        &mut captures,
    );
    assert_eq!(
        mismatch_of(
            json!({"$each": {"ok": true}}),
            &json!([{"ok": true}, {"ok": false}])
        ),
        "at `[1].ok`: expected true, got false"
    );
    matched(json!({"$len": 2}), &json!([1, 2]), &mut captures);
    assert_eq!(
        mismatch_of(json!({"$len": 2}), &json!([1])),
        "at `$`: expected 2 elements, got 1"
    );
}

#[test]
fn utf8_is_the_base64_the_json_mapping_writes_bytes_as() {
    let mut captures = Captures::new();
    matched(
        json!({"payload": {"$utf8": "hello"}}),
        &json!({"payload": "aGVsbG8="}),
        &mut captures,
    );
}

#[test]
fn a_doubled_dollar_is_a_literal_string_that_starts_with_a_dollar() {
    let mut captures = Captures::new();
    matched(json!("$$price"), &json!("$price"), &mut captures);
    assert_eq!(captures, Captures::new());
}

#[test]
fn a_string_that_only_starts_with_a_dollar_is_a_literal_unless_it_is_a_name() {
    let mut captures = Captures::new();
    matched(json!("$not a name"), &json!("$not a name"), &mut captures);
    assert_eq!(captures, Captures::new());
}

#[test]
fn substitute_fills_each_name_in_nested_values() {
    let mut captures = Captures::new();
    matched(
        json!({"a": "$id", "b": "$n"}),
        &json!({"a": "c-1", "b": 7}),
        &mut captures,
    );
    assert_eq!(
        substitute(
            &json!({"call_id": "$id", "list": ["$n", {"deep": "$id"}], "keep": "x"}),
            &captures
        )
        .unwrap(),
        json!({"call_id": "c-1", "list": [7, {"deep": "c-1"}], "keep": "x"})
    );
}

#[test]
fn substitute_refuses_a_name_nothing_bound() {
    assert_eq!(
        substitute(&json!({"call_id": "$id"}), &Captures::new()).unwrap_err(),
        SubstitutionError::Unbound {
            name: "id".to_owned()
        }
    );
}

#[test]
fn substitute_turns_utf8_into_base64_and_unescapes_a_doubled_dollar() {
    assert_eq!(
        substitute(
            &json!({"payload": {"$utf8": "hello"}, "text": "$$x"}),
            &Captures::new()
        )
        .unwrap(),
        json!({"payload": "aGVsbG8=", "text": "$x"})
    );
}

#[test]
fn the_named_groups_of_a_regex_bind_captures_that_later_values_must_agree_with() {
    let mut captures = Captures::new();
    matched(
        json!({"$regex": "^(?P<sdk>[a-z-]+)/(?P<version>[0-9.]+)$"}),
        &json!("ostrel-rust/0.1.0"),
        &mut captures,
    );
    assert_eq!(captures.get("sdk"), Some(&json!("ostrel-rust")));
    assert_eq!(captures.get("version"), Some(&json!("0.1.0")));

    matched(
        json!({"sdk": "$sdk", "v": "$version"}),
        &json!({"sdk": "ostrel-rust", "v": "0.1.0"}),
        &mut captures,
    );
    assert!(
        parsed(json!({"sdk": "$sdk"}))
            .matches(&json!({"sdk": "ostrel-java"}), &mut captures)
            .is_err()
    );
}

#[test]
fn a_regex_whose_group_disagrees_with_a_bound_capture_does_not_match_and_binds_nothing() {
    let mut captures = Captures::new();
    matched(json!("$sdk"), &json!("ostrel-rust"), &mut captures);
    let outcome = parsed(json!({"$regex": "^(?P<sdk>[a-z-]+)/(?P<version>[0-9.]+)$"}))
        .matches(&json!("ostrel-java/1.0.0"), &mut captures);
    assert!(outcome.is_err());
    assert_eq!(captures.get("version"), None);
}

#[test]
fn set_matches_an_array_in_any_order_and_nothing_else() {
    let mut captures = Captures::new();
    matched(
        json!({"$set": ["drain_ack", "progress", "resume", "streams"]}),
        &json!(["streams", "resume", "drain_ack", "progress"]),
        &mut captures,
    );
    assert_eq!(
        mismatch_of(json!({"$set": ["a", "b"]}), &json!(["a", "c"])),
        "at `$`: expected the elements [\"a\",\"b\"] in any order, got [\"a\",\"c\"]"
    );
    assert_eq!(
        mismatch_of(json!({"$set": ["a", "b"]}), &json!(["a"])),
        "at `$`: expected 2 elements, got 1"
    );
    assert_eq!(
        mismatch_of(json!({"$set": ["a", "b"]}), &json!(["a", "b", "b"])),
        "at `$`: expected 2 elements, got 3"
    );
    assert_eq!(
        mismatch_of(json!({"$set": ["a", "a"]}), &json!(["a", "b"])),
        "at `$`: expected the elements [\"a\",\"a\"] in any order, got [\"a\",\"b\"]"
    );
    assert_eq!(
        mismatch_of(json!({"$set": ["a"]}), &json!("a")),
        "at `$`: expected an array, got \"a\""
    );
}

#[test]
fn set_pairs_each_pattern_with_a_distinct_element_and_binds_what_the_pairing_needs() {
    let mut captures = Captures::new();
    matched(
        json!({"$set": [{"id": "$first", "kind": "a"}, {"id": "$second", "kind": "b"}]}),
        &json!([{"id": 2, "kind": "b"}, {"id": 1, "kind": "a"}]),
        &mut captures,
    );
    assert_eq!(captures.get("first"), Some(&json!(1)));
    assert_eq!(captures.get("second"), Some(&json!(2)));

    let mut kept = Captures::new();
    let failed = parsed(json!({"$set": [{"id": "$x", "kind": "a"}, {"kind": "z"}]}))
        .matches(&json!([{"id": 9, "kind": "a"}, {"kind": "b"}]), &mut kept);
    assert!(failed.is_err());
    assert_eq!(kept.get("x"), None);
}

#[test]
fn set_takes_an_array_of_patterns() {
    assert_eq!(
        Pattern::parse(&json!({"$set": "a"})).unwrap_err(),
        PatternError::BadOperand {
            path: "$".to_owned(),
            name: "$set".to_owned(),
            wants: "an array"
        }
    );
}
