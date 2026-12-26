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
    SharedLibrary::parse(LIBRARY).unwrap()
}

fn real_library() -> SharedLibrary {
    SharedLibrary::parse(include_str!("scripts/shared.lua")).unwrap()
}

#[test]
fn a_body_reaches_what_it_names_and_what_that_names_in_the_original_order() {
    assert_eq!(
        library().reaching("return b()").unwrap(),
        "local ZERO = 0\n-- Leads a.\nlocal function a() return ZERO end\nlocal function b() return a() end\n"
    );
}

#[test]
fn a_body_that_names_nothing_reaches_nothing() {
    assert_eq!(library().reaching("return 1").unwrap(), "");
}

#[test]
fn text_before_the_first_declaration_is_always_carried() {
    let library = SharedLibrary::parse("-- Lead.\n\nlocal function a() end\n").unwrap();

    assert_eq!(library.reaching("return 1").unwrap(), "-- Lead.\n\n");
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
        assert_eq!(library().reaching(body).unwrap(), "", "{what}: {body}");
    }
}

#[test]
fn a_name_after_a_concatenation_is_a_reference() {
    let reached = library().reaching("return 'x' .. unused()").unwrap();

    assert_eq!(reached, "local function unused() return 1 end\n");
}

#[test]
fn a_name_inside_a_nested_function_or_a_table_is_a_reference() {
    let reached = library()
        .reaching("return {run = function() return unused() end}")
        .unwrap();

    assert_eq!(reached, "local function unused() return 1 end\n");
}

#[test]
fn a_function_that_calls_itself_is_carried_once() {
    assert_eq!(
        library().reaching("return recursive(3)").unwrap(),
        "local function recursive(n)\n  if n > 0 then\n    return recursive(n - 1)\n  end\nend\n"
    );
}

#[test]
fn a_variable_a_reached_function_assigns_is_carried_with_it() {
    assert_eq!(
        library().reaching("raise()").unwrap(),
        "local flag = false\nlocal function raise() flag = true end\n"
    );
}

#[test]
fn every_name_of_a_declaration_with_several_names_reaches_it() {
    let declaration = "local first, second = 1, 2\n";

    assert_eq!(library().reaching("return first").unwrap(), declaration);
    assert_eq!(library().reaching("return second").unwrap(), declaration);
}

#[test]
fn a_table_declaration_is_reached_by_its_name_and_reaches_what_it_calls() {
    assert_eq!(
        library().reaching("table_of.run()").unwrap(),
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
    )
    .unwrap();
    let original = SharedLibrary::parse(
        "local function a() return 1 end\nlocal function unused() return 1 end\n",
    )
    .unwrap();
    let a_edited = SharedLibrary::parse(
        "local function a() return 3 end\nlocal function unused() return 1 end\n",
    )
    .unwrap();

    assert_eq!(
        edited.reaching("return a()").unwrap(),
        original.reaching("return a()").unwrap()
    );
    assert_ne!(
        a_edited.reaching("return a()").unwrap(),
        original.reaching("return a()").unwrap()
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
        library.reaching(&every_name).unwrap(),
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
    SharedLibrary::parse(TABLES).unwrap()
}

#[test]
fn a_table_is_carried_with_only_the_fields_a_body_names() {
    assert_eq!(
        tables().reaching("return keys.two(1)").unwrap(),
        "local keys = {\n  two = function(x)\n    return 'two' .. x\n  end,\n}\n"
    );
}

#[test]
fn the_fields_carried_keep_the_order_of_the_table() {
    assert_eq!(
        tables()
            .reaching("return keys.three() + keys.two(1)")
            .unwrap(),
        "local keys = {\n  two = function(x)\n    return 'two' .. x\n  end,\n  three = function() return 3 end,\n}\n"
    );
}

#[test]
fn a_field_reaches_what_it_names() {
    assert_eq!(
        tables().reaching("return keys.one()").unwrap(),
        "local function plain() return 1 end\nlocal keys = {\n  one = function() return plain() end,\n}\n"
    );
}

#[test]
fn a_field_of_one_table_reaches_a_field_of_another() {
    assert_eq!(
        tables().reaching("return other.go()").unwrap(),
        "local keys = {\n  three = function() return 3 end,\n}\nlocal other = {\n  go = function() return keys.three() end,\n}\n"
    );
}

#[test]
fn a_table_used_as_a_whole_is_carried_whole() {
    assert_eq!(
        tables()
            .reaching("for name, make in pairs(other) do end")
            .unwrap(),
        "local keys = {\n  three = function() return 3 end,\n}\nlocal other = {\n  go = function() return keys.three() end,\n  stay = function() return 0 end,\n}\n"
    );
}

#[test]
fn a_field_the_table_does_not_have_is_refused_naming_the_table_and_the_field() {
    let refused = tables().reaching("return keys.four()").unwrap_err();

    assert_eq!(
        refused,
        UnknownField {
            table: "keys".to_owned(),
            field: "four".to_owned()
        }
    );
    assert_eq!(
        refused.to_string(),
        "`keys.four` is not a field of the table `keys` of the shared library: a field starts a line as two spaces, its name and ` = `"
    );
}

#[test]
fn a_field_written_in_a_shape_the_split_does_not_know_is_refused_when_a_script_uses_it() {
    let library = SharedLibrary::parse(
        "local keys = {\n  one = function() return 1 end,\n  two=function() return 2 end,\n  [\"three\"] = 3,\n    four = 4,\n}\n",
    )
    .unwrap();

    for field in ["two", "three", "four"] {
        assert_eq!(
            library.reaching(&format!("return keys.{field}()")),
            Err(UnknownField {
                table: "keys".to_owned(),
                field: field.to_owned()
            }),
            "{field}"
        );
    }
    assert_eq!(
        library.reaching("return keys.one()").unwrap(),
        "local keys = {\n  one = function() return 1 end,\n  two=function() return 2 end,\n  [\"three\"] = 3,\n    four = 4,\n}\n"
    );
}

#[test]
fn a_misshapen_field_used_by_a_shared_declaration_is_refused_when_a_script_reaches_it() {
    let library = SharedLibrary::parse(
        "local keys = {\n  one = function() return 1 end,\n  two=function() return 2 end,\n}\nlocal function uses_two() return keys.two() end\n",
    )
    .unwrap();

    assert_eq!(
        library.reaching("return uses_two()"),
        Err(UnknownField {
            table: "keys".to_owned(),
            field: "two".to_owned()
        })
    );
    assert_eq!(library.reaching("return 1").unwrap(), "");
}

#[test]
fn a_script_that_uses_a_field_the_library_lacks_is_refused_naming_the_script() {
    let refused = tables()
        .assemble("probe", "return keys.four()")
        .unwrap_err();

    assert_eq!(
        refused.to_string(),
        "script `probe` uses `keys.four`, which is not a field of the table `keys` of the shared library: a field starts a line as two spaces, its name and ` = `"
    );
}

#[test]
fn a_library_with_a_top_level_line_that_is_no_declaration_is_refused() {
    let refused = SharedLibrary::parse(
        "local t = {\n  a = 1,\n}\nredis.setresp(3)\nlocal function f() end\n",
    )
    .err()
    .unwrap();

    assert_eq!(
        refused,
        LibraryError::StrayLine {
            line: 4,
            text: "redis.setresp(3)".to_owned()
        }
    );
    assert_eq!(
        refused.to_string(),
        "line 4 of the shared library is `redis.setresp(3)`: a top-level line is a `local` declaration, `end`, `}`, a comment or blank"
    );
}

#[test]
fn comments_blank_lines_end_and_closing_braces_are_top_level_lines_of_a_library() {
    assert!(
        SharedLibrary::parse(
            "-- c\n\nlocal function f()\n  return 1\nend\nlocal t = {\n  a = 1,\n}\n"
        )
        .is_ok()
    );
}

#[test]
fn the_shared_library_itself_has_only_declarations_at_its_top_level() {
    assert!(SharedLibrary::parse(include_str!("scripts/shared.lua")).is_ok());
}

#[test]
fn a_key_field_an_assembly_left_out_is_found() {
    let library = tables();
    let kept = library.reaching("return keys.two(1)").unwrap();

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

#[test]
fn a_field_of_one_table_does_not_stand_for_the_same_field_of_another() {
    let library = SharedLibrary::parse(
        "local keys = {\n  call = function(id) return id end,\n}\nlocal channels = {\n  call = function(id) return id end,\n}\n",
    )
    .unwrap();
    let keys_only =
        "local keys = {\n  call = function(id) return id end,\n}\nlocal channels = {\n}\n";

    assert_eq!(
        library.missing_fields_from(&format!(
            "{keys_only}return keys.call(1) + channels.call(1)"
        )),
        ["channels.call"]
    );
    assert_eq!(
        library.missing_fields_from(&format!("{keys_only}return keys.call(1)")),
        Vec::<String>::new()
    );
}

#[test]
fn a_use_of_a_field_the_library_lacks_is_reported_by_the_guard_too() {
    let library = tables();
    let assembled =
        "local keys = {\n  two = function(x)\n    return 'two' .. x\n  end,\n}\nreturn keys.nine()";

    assert_eq!(library.missing_fields_from(assembled), ["keys.nine"]);
}

#[tokio::test]
async fn a_real_server_compiles_every_assembled_script_under_each_time_source() {
    use crate::test_support::TestRedis;

    let redis = TestRedis::start().await;
    let mut admin = redis.admin().await;
    let prefix = KeyPrefix::new("p:").unwrap();
    let mut sources = vec![Scripts::new(TimeSource::Redis, &prefix)];
    #[cfg(feature = "test-clock")]
    sources.push(Scripts::new(
        TimeSource::Injected(std::sync::Arc::new(ostrel_backend::ManualClock::new(
            ostrel_values::Ts::try_from(1_000).unwrap(),
        ))),
        &prefix,
    ));

    for scripts in sources {
        for name in ScriptName::ALL {
            let script = scripts.script(name);
            let sha: String = redis::cmd("SCRIPT")
                .arg("LOAD")
                .arg(&script.source)
                .query_async(&mut admin)
                .await
                .unwrap_or_else(|error| {
                    panic!("script {} does not compile: {error}", name.as_str())
                });
            assert_eq!(sha, script.sha, "script {}", name.as_str());
        }
    }
}
