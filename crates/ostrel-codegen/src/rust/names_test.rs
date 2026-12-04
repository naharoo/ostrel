use super::*;

#[test]
fn a_field_or_method_name_becomes_snake_case_as_the_message_generator_writes_it() {
    for (proto, rust) in [
        ("FooBar", "foo_bar"),
        ("FooBarBAZ", "foo_bar_baz"),
        ("XMLHttpRequest", "xml_http_request"),
        ("FUZZ_BUSTER", "fuzz_buster"),
        ("foo_bar_baz", "foo_bar_baz"),
        ("fieldname1", "fieldname1"),
        ("field__name4_", "field_name4"),
        ("field_0_name6", "field_0_name6"),
        ("fieldName7", "field_name7"),
        ("Create", "create"),
    ] {
        assert_eq!(snake(proto), rust, "{proto}");
    }
}

#[test]
fn a_name_that_is_a_keyword_becomes_a_raw_identifier() {
    for (proto, rust) in [
        ("Move", "r#move"),
        ("type", "r#type"),
        ("Match", "r#match"),
        ("Gen", "r#gen"),
        ("Await", "r#await"),
    ] {
        assert_eq!(snake(proto), rust, "{proto}");
    }
}

#[test]
fn a_name_that_is_no_raw_identifier_keeps_a_trailing_underscore() {
    for (proto, rust) in [
        ("self", "self_"),
        ("Super", "super_"),
        ("crate", "crate_"),
        ("extern", "extern_"),
    ] {
        assert_eq!(snake(proto), rust, "{proto}");
    }
}

#[test]
fn a_name_that_starts_with_a_digit_is_prefixed() {
    assert_eq!(snake("0foo"), "_0foo");
}

#[test]
fn a_type_name_becomes_upper_camel_case_as_the_message_generator_writes_it() {
    for (proto, rust) in [
        ("CreateOrderRequest", "CreateOrderRequest"),
        ("FOO_BAR", "FooBar"),
        ("fuzzBuster", "FuzzBuster"),
        ("order_line", "OrderLine"),
        ("self", "Self_"),
    ] {
        assert_eq!(upper_camel(proto), rust, "{proto}");
    }
}

#[test]
fn an_op_constant_shouts_the_method_name() {
    for (proto, rust) in [
        ("Create", "CREATE"),
        ("CreateOrder", "CREATE_ORDER"),
        ("Move", "MOVE"),
        ("XMLHttpRequest", "XML_HTTP_REQUEST"),
        ("quote_all", "QUOTE_ALL"),
    ] {
        assert_eq!(screaming_snake(proto), rust, "{proto}");
    }
}
