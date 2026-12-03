use ostrel_auth::cel::{CelEnvironment, CompileError};

use crate::support::compiler;

fn compile(source: &str) -> Result<(), CompileError> {
    compiler()
        .compile_config_expression::<bool>(CelEnvironment::AuthzServe, source)
        .map(drop)
}

fn no_overload(function: &str, arguments: usize, receiver: bool) -> Result<(), CompileError> {
    Err(CompileError::NoOverloadForArity {
        function: function.to_owned(),
        arguments,
        receiver,
    })
}

#[test]
fn standard_library_functions_are_accepted() {
    for source in [
        "size(group) > 0",
        "group.size() > 0",
        "group.startsWith('a') || group.endsWith('z') || group.contains('m')",
        "group.matches('^[a-z]+$')",
        "int('1') == 1 && uint('1') == 1u && double('1.5') > 1.0 && string(1) == '1'",
        "bool('true') && bytes('a') == b'a'",
        "timestamp('2026-01-01T00:00:00Z') < now && duration('1s') > duration('0s')",
        "now.getFullYear() > 2000",
        "type(group) == string && dyn(group) == group",
        "[1, 2].all(x, x > 0) && [1].exists_one(x, x == 1) && [1].map(x, x * 2) == [2] && [1].filter(x, x > 0) == [1]",
    ] {
        assert_eq!(compile(source), Ok(()), "{source}");
    }
}

#[test]
fn listed_strings_extension_functions_are_accepted() {
    for source in [
        "group.split(',').size() > 0",
        "group.split(',', 2).size() > 0",
        "group.lowerAscii() == 'a'",
        "group.upperAscii() == 'A'",
        "group.replace('a', 'b') == 'b'",
        "group.replace('a', 'b', 1) == 'b'",
        "group.trim() == 'a'",
        "['a', 'b'].join(',') == 'a,b'",
        "['a', 'b'].join() == 'ab'",
    ] {
        assert_eq!(compile(source), Ok(()), "{source}");
    }
}

#[test]
fn unknown_function_is_rejected() {
    assert_eq!(
        compile("frobnicate(group)"),
        Err(CompileError::UnknownFunction {
            name: "frobnicate".to_owned()
        })
    );
}

#[test]
fn unknown_member_function_is_rejected() {
    assert_eq!(
        compile("group.frobnicate()"),
        Err(CompileError::UnknownFunction {
            name: "frobnicate".to_owned()
        })
    );
}

#[test]
fn strings_extension_functions_outside_the_listed_ones_are_rejected() {
    for (source, name) in [
        ("group.charAt(0) == 'a'", "charAt"),
        ("group.indexOf('a') == 0", "indexOf"),
        ("group.substring(1) == 'a'", "substring"),
        ("group.reverse() == 'a'", "reverse"),
        ("'%s'.format([group]) == 'a'", "format"),
    ] {
        assert_eq!(
            compile(source),
            Err(CompileError::UnknownFunction {
                name: name.to_owned()
            }),
            "{source}"
        );
    }
}

#[test]
fn optional_library_functions_are_rejected() {
    assert_eq!(
        compile("optional.none() == optional.none()"),
        Err(CompileError::UnknownFunction {
            name: "optional.none".to_owned()
        })
    );
}

#[test]
fn namespaced_strings_extension_functions_are_rejected() {
    assert_eq!(
        compile("strings.quote(group) == group"),
        Err(CompileError::UnknownFunction {
            name: "strings.quote".to_owned()
        })
    );
}

#[test]
fn too_many_arguments_are_rejected() {
    assert_eq!(
        compile("size(group, group) > 0"),
        no_overload("size", 2, false)
    );
}

#[test]
fn too_few_arguments_are_rejected() {
    assert_eq!(
        compile("group.startsWith()"),
        no_overload("startsWith", 0, true)
    );
}

#[test]
fn arguments_to_a_nullary_member_function_are_rejected() {
    assert_eq!(
        compile("group.lowerAscii('x') == 'x'"),
        no_overload("lowerAscii", 1, true)
    );
}

#[test]
fn member_function_called_globally_is_rejected() {
    assert_eq!(
        compile("startsWith(group, 'a')"),
        no_overload("startsWith", 2, false)
    );
}

#[test]
fn global_function_called_as_member_is_rejected() {
    assert_eq!(
        compile("group.timestamp() < now"),
        no_overload("timestamp", 0, true)
    );
}
