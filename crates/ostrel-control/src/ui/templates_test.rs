//! What no template of the UI may hold, read from the files and not from one rendering.

use std::fs;
use std::path::PathBuf;

use super::test_support::assert_no_inline_code_and_no_series;

fn templates() -> Vec<(String, String)> {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("templates/ui");
    let mut found: Vec<(String, String)> = fs::read_dir(&directory)
        .expect("the templates directory reads")
        .map(|entry| {
            let path = entry.expect("an entry reads").path();
            (
                path.file_name().unwrap().to_string_lossy().into_owned(),
                fs::read_to_string(&path).expect("a template reads"),
            )
        })
        .collect();
    found.sort();
    found
}

#[test]
fn the_templates_are_the_ones_the_pages_are_made_of() {
    let names: Vec<String> = templates().into_iter().map(|(name, _)| name).collect();

    for expected in [
        "base.html",
        "overview.html",
        "no_role.html",
        "signin.html",
        "sprite.html",
    ] {
        assert!(
            names.iter().any(|name| name == expected),
            "{expected} in {names:?}"
        );
    }
}

#[test]
fn no_template_holds_an_inline_script_an_inline_style_or_an_event_handler() {
    for (name, text) in templates() {
        assert_no_inline_code_and_no_series(&text, &name);
    }
}

#[test]
fn the_base_template_turns_off_what_htmx_would_do_against_the_content_security_policy() {
    let base = templates()
        .into_iter()
        .find(|(name, _)| name == "base.html")
        .unwrap()
        .1;

    for setting in [
        "\"includeIndicatorStyles\":false",
        "\"allowEval\":false",
        "\"allowScriptTags\":false",
        "\"historyCacheSize\":0",
    ] {
        assert!(base.contains(setting), "{setting}");
    }
}

#[test]
fn no_template_loads_anything_from_outside_the_control_port() {
    for (name, text) in templates() {
        for outside in ["http://", "https://", "//cdn", "@import"] {
            assert!(!text.contains(outside), "{name} holds `{outside}`");
        }
    }
}
