use super::*;
use crate::keys::KeyPrefix;
use crate::scripts::{ScriptName, Scripts};
use crate::time::TimeSource;

const LIBRARY: &str = "\
local ZERO = 0
-- Leads a.
local function a() return ZERO end
local function b() return a() end
local function unused() return 1 end
local function c(t) return t.unused end
local function d() return 'unused' end
local function recursive(n)
  if n > 0 then
    return recursive(n - 1)
  end
end
local flag = false
local function raise() flag = true end
local first, second = 1, 2
local table_of = {
  run = function() return a() end,
}
";

fn library() -> SharedLibrary {
    SharedLibrary::parse(LIBRARY)
}

fn real_library() -> SharedLibrary {
    SharedLibrary::parse(include_str!("scripts/shared.lua"))
}

#[test]
fn a_body_reaches_what_it_names_and_what_that_names_in_the_original_order() {
    assert_eq!(
        library().reaching("return b()"),
        "local ZERO = 0\n-- Leads a.\nlocal function a() return ZERO end\nlocal function b() return a() end\n"
    );
}

#[test]
fn a_body_that_names_nothing_reaches_nothing() {
    assert_eq!(library().reaching("return 1"), "");
}

#[test]
fn text_before_the_first_declaration_is_always_carried() {
    let library = SharedLibrary::parse("-- Lead.\n\nlocal function a() end\n");

    assert_eq!(library.reaching("return 1"), "-- Lead.\n\n");
}

#[test]
fn a_name_that_is_not_a_variable_is_not_a_reference() {
    let cases = [
        ("a field", "return t.unused"),
        ("a field after whitespace", "return t.\n  unused"),
        ("a method", "return t:unused()"),
        ("a double quoted string", "return \"unused\""),
        ("a single quoted string", "return 'unused'"),
        ("a string with an escaped quote", "return 'it\\'s unused'"),
        ("a long string", "return [[unused]]"),
        ("a long string with a level", "return [==[ ]] unused ]==]"),
        ("a line comment", "return 1 -- unused"),
        ("a long comment", "--[[ unused\nunused ]] return 1"),
        (
            "a long comment with a level",
            "--[==[ ]] unused ]==] return 1",
        ),
    ];

    for (what, body) in cases {
        assert_eq!(library().reaching(body), "", "{what}: {body}");
    }
}

#[test]
fn a_name_after_a_concatenation_is_a_reference() {
    let reached = library().reaching("return 'x' .. unused()");

    assert_eq!(reached, "local function unused() return 1 end\n");
}

#[test]
fn a_name_inside_a_nested_function_or_a_table_is_a_reference() {
    let reached = library().reaching("return {run = function() return unused() end}");

    assert_eq!(reached, "local function unused() return 1 end\n");
}

#[test]
fn a_function_that_calls_itself_is_carried_once() {
    assert_eq!(
        library().reaching("return recursive(3)"),
        "local function recursive(n)\n  if n > 0 then\n    return recursive(n - 1)\n  end\nend\n"
    );
}

#[test]
fn a_variable_a_reached_function_assigns_is_carried_with_it() {
    assert_eq!(
        library().reaching("raise()"),
        "local flag = false\nlocal function raise() flag = true end\n"
    );
}

#[test]
fn every_name_of_a_declaration_with_several_names_reaches_it() {
    let declaration = "local first, second = 1, 2\n";

    assert_eq!(library().reaching("return first"), declaration);
    assert_eq!(library().reaching("return second"), declaration);
}

#[test]
fn a_table_declaration_is_reached_by_its_name_and_reaches_what_it_calls() {
    assert_eq!(
        library().reaching("table_of.run()"),
        "local ZERO = 0\n-- Leads a.\nlocal function a() return ZERO end\nlocal table_of = {\n  run = function() return a() end,\n}\n"
    );
}

#[test]
fn the_names_are_every_name_the_library_declares_in_order() {
    assert_eq!(
        library().names().collect::<Vec<_>>(),
        [
            "ZERO",
            "a",
            "b",
            "unused",
            "c",
            "d",
            "recursive",
            "flag",
            "raise",
            "first",
            "second",
            "table_of"
        ]
    );
}

#[test]
fn an_edit_of_a_declaration_a_body_does_not_reach_leaves_what_it_carries_unchanged() {
    let edited = SharedLibrary::parse(
        "local function a() return 1 end\nlocal function unused() return 2 end\n",
    );
    let original = SharedLibrary::parse(
        "local function a() return 1 end\nlocal function unused() return 1 end\n",
    );
    let a_edited = SharedLibrary::parse(
        "local function a() return 3 end\nlocal function unused() return 1 end\n",
    );

    assert_eq!(
        edited.reaching("return a()"),
        original.reaching("return a()")
    );
    assert_ne!(
        a_edited.reaching("return a()"),
        original.reaching("return a()")
    );
}

#[test]
fn identifiers_are_the_variables_a_text_uses() {
    assert_eq!(
        identifiers("local x = f(y.z, 'w') .. g:h() -- v\nreturn x"),
        ["local", "x", "f", "y", "g", "return", "x"]
    );
}

#[test]
fn a_use_of_a_name_the_assembly_does_not_declare_is_found() {
    let library = library();

    assert_eq!(
        library.missing_from("local function a() end\nreturn b()"),
        ["b"]
    );
    assert_eq!(
        library.missing_from("local function a() end\nlocal function b() end\nreturn b()"),
        Vec::<&str>::new()
    );
    assert_eq!(
        library.missing_from("local function a() end\nreturn t.b, 'b' -- b"),
        Vec::<&str>::new()
    );
}

#[test]
fn what_the_whole_library_reaches_is_the_whole_library() {
    let library = real_library();
    let every_name = library.names().collect::<Vec<_>>().join("\n");

    assert_eq!(
        library.reaching(&every_name),
        include_str!("scripts/shared.lua")
    );
}

#[test]
fn every_script_declares_every_shared_name_it_uses() {
    let library = real_library();
    let scripts = Scripts::new(TimeSource::Redis, &KeyPrefix::new("p:").unwrap());

    for name in ScriptName::ALL {
        let source = &scripts.script(name).source;
        let (_prelude, library_and_body) = source
            .split_once("local MAX_REVISION = 4294967295\n")
            .unwrap();
        assert_eq!(
            library.missing_from(library_and_body),
            Vec::<&str>::new(),
            "script {}",
            name.as_str()
        );
    }
}

#[test]
fn no_script_reaches_a_shared_declaration_by_a_dynamic_name() {
    let dynamic = [
        "_G",
        "_ENV",
        "load",
        "loadstring",
        "getfenv",
        "setfenv",
        "rawget",
        "rawset",
    ];
    let mut texts = vec![("shared", include_str!("scripts/shared.lua"))];
    texts.extend(ScriptName::ALL.map(|name| (name.as_str(), name.body())));

    for (what, text) in texts {
        let used: Vec<_> = identifiers(text)
            .into_iter()
            .filter(|word| dynamic.contains(word))
            .collect();
        assert_eq!(used, Vec::<&str>::new(), "{what}");
    }
}

const TABLES: &str = "\
local function plain() return 1 end
local keys = {
  one = function() return plain() end,
  two = function(x)
    return 'two' .. x
  end,
  three = function() return 3 end,
}
local other = {
  go = function() return keys.three() end,
  stay = function() return 0 end,
}
";

fn tables() -> SharedLibrary {
    SharedLibrary::parse(TABLES)
}

#[test]
fn a_table_is_carried_with_only_the_fields_a_body_names() {
    assert_eq!(
        tables().reaching("return keys.two(1)"),
        "local keys = {\n  two = function(x)\n    return 'two' .. x\n  end,\n}\n"
    );
}

#[test]
fn the_fields_carried_keep_the_order_of_the_table() {
    assert_eq!(
        tables().reaching("return keys.three() + keys.two(1)"),
        "local keys = {\n  two = function(x)\n    return 'two' .. x\n  end,\n  three = function() return 3 end,\n}\n"
    );
}

#[test]
fn a_field_reaches_what_it_names() {
    assert_eq!(
        tables().reaching("return keys.one()"),
        "local function plain() return 1 end\nlocal keys = {\n  one = function() return plain() end,\n}\n"
    );
}

#[test]
fn a_field_of_one_table_reaches_a_field_of_another() {
    assert_eq!(
        tables().reaching("return other.go()"),
        "local keys = {\n  three = function() return 3 end,\n}\nlocal other = {\n  go = function() return keys.three() end,\n}\n"
    );
}

#[test]
fn a_table_used_as_a_whole_is_carried_whole() {
    assert_eq!(
        tables().reaching("for name, make in pairs(other) do end"),
        "local keys = {\n  three = function() return 3 end,\n}\nlocal other = {\n  go = function() return keys.three() end,\n  stay = function() return 0 end,\n}\n"
    );
}

#[test]
fn a_field_name_that_is_no_field_of_the_table_carries_no_field() {
    assert_eq!(
        tables().reaching("return keys.four()"),
        "local keys = {\n}\n"
    );
}

#[test]
fn a_key_field_an_assembly_left_out_is_found() {
    let library = tables();
    let kept = library.reaching("return keys.two(1)");

    assert_eq!(
        library.missing_from(&format!("{kept}return keys.two(1) + keys.three()")),
        Vec::<&str>::new(),
        "the names of the table are declared"
    );
    assert_eq!(
        library.missing_fields_from(&format!("{kept}return keys.two(1) + keys.three()")),
        ["keys.three"]
    );
    assert_eq!(
        library.missing_fields_from(&format!("{kept}return keys.two(1)")),
        Vec::<String>::new()
    );
}

#[test]
fn every_script_declares_every_shared_table_field_it_uses() {
    let library = real_library();
    let scripts = Scripts::new(TimeSource::Redis, &KeyPrefix::new("p:").unwrap());

    for name in ScriptName::ALL {
        assert_eq!(
            library.missing_fields_from(&scripts.script(name).source),
            Vec::<String>::new(),
            "script {}",
            name.as_str()
        );
    }
}

#[test]
fn a_script_carries_the_key_builders_it_uses_and_not_the_others() {
    let scripts = Scripts::new(TimeSource::Redis, &KeyPrefix::new("p:").unwrap());

    let admit = &scripts.script(ScriptName::Admit).source;

    assert!(admit.contains("  answer = function(call_id)"));
    assert!(!admit.contains("  contract_blob = function("));
    assert!(!admit.contains("  dek = function("));
}
