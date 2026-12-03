use cel::common::types::{BYTES_TYPE, DOUBLE_TYPE};

use super::super::test_support::runtime;
use super::*;

fn catalogue() -> FunctionCatalogue {
    FunctionCatalogue::new(runtime())
}

fn unknown(name: &str) -> Result<Shape, CompileError> {
    Err(CompileError::UnknownFunction {
        name: name.to_owned(),
    })
}

#[test]
fn standard_global_function_resolves() {
    assert_eq!(
        catalogue().resolve("size", CallStyle::Global, 1),
        Ok(Shape::Dyn)
    );
}

#[test]
fn standard_receiver_function_resolves() {
    assert_eq!(
        catalogue().resolve("startsWith", CallStyle::Receiver, 1),
        Ok(Shape::Dyn)
    );
}

#[test]
fn matches_is_part_of_the_dialect_in_both_call_styles() {
    assert_eq!(
        catalogue().resolve("matches", CallStyle::Receiver, 1),
        Ok(Shape::Dyn)
    );
    assert_eq!(
        catalogue().resolve("matches", CallStyle::Global, 2),
        Ok(Shape::Dyn)
    );
}

#[test]
fn listed_strings_extension_functions_resolve() {
    let calls = [
        ("split", 1),
        ("lowerAscii", 0),
        ("upperAscii", 0),
        ("replace", 2),
        ("trim", 0),
        ("join", 0),
    ];
    for (name, arguments) in calls {
        assert_eq!(
            catalogue().resolve(name, CallStyle::Receiver, arguments),
            Ok(Shape::Dyn),
            "{name}"
        );
    }
}

#[test]
fn unlisted_strings_extension_functions_are_unknown() {
    for name in [
        "charAt",
        "indexOf",
        "lastIndexOf",
        "substring",
        "format",
        "reverse",
        "strings.quote",
    ] {
        assert_eq!(
            catalogue().resolve(name, CallStyle::Receiver, 1),
            unknown(name),
            "{name}"
        );
    }
}

#[test]
fn optional_library_functions_are_unknown() {
    for name in ["optional.of", "optional.none", "optional.ofNonZeroValue"] {
        assert_eq!(
            catalogue().resolve(name, CallStyle::Global, 1),
            unknown(name),
            "{name}"
        );
    }
}

#[test]
fn undeclared_function_is_unknown() {
    assert_eq!(
        catalogue().resolve("frobnicate", CallStyle::Global, 1),
        unknown("frobnicate")
    );
    assert_eq!(catalogue().resolve("", CallStyle::Global, 0), unknown(""));
}

#[test]
fn global_call_with_wrong_argument_count_has_no_overload() {
    assert_eq!(
        catalogue().resolve("size", CallStyle::Global, 2),
        Err(CompileError::NoOverloadForArity {
            function: "size".to_owned(),
            arguments: 2,
            receiver: false,
        })
    );
}

#[test]
fn receiver_call_with_wrong_argument_count_has_no_overload() {
    assert_eq!(
        catalogue().resolve("startsWith", CallStyle::Receiver, 0),
        Err(CompileError::NoOverloadForArity {
            function: "startsWith".to_owned(),
            arguments: 0,
            receiver: true,
        })
    );
}

#[test]
fn receiver_only_function_called_globally_has_no_overload() {
    assert_eq!(
        catalogue().resolve("lowerAscii", CallStyle::Global, 1),
        Err(CompileError::NoOverloadForArity {
            function: "lowerAscii".to_owned(),
            arguments: 1,
            receiver: false,
        })
    );
}

#[test]
fn overloads_declaring_differing_results_resolve_to_dyn() {
    assert_eq!(
        catalogue().resolve("size", CallStyle::Global, 1),
        Ok(Shape::Dyn)
    );
}

#[test]
fn declared_bool_string_and_int_results_have_their_shape() {
    assert_eq!(shape_of(&BOOL_TYPE), Shape::Bool);
    assert_eq!(shape_of(&STRING_TYPE), Shape::String);
    assert_eq!(shape_of(&INT_TYPE), Shape::Int);
}

#[test]
fn other_declared_results_are_dyn() {
    assert_eq!(shape_of(&DOUBLE_TYPE), Shape::Dyn);
    assert_eq!(shape_of(&BYTES_TYPE), Shape::Dyn);
}
