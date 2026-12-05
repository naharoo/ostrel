use std::ffi::OsString;

use super::*;

fn argv0(program: &str) -> OsString {
    OsString::from(program)
}

#[test]
fn a_program_named_after_the_plugin_is_the_plugin() {
    assert!(invoked_as_plugin(Some(&argv0(PLUGIN_NAME))));
}

#[test]
fn a_plugin_installed_anywhere_is_still_the_plugin() {
    assert!(invoked_as_plugin(Some(&argv0(&format!(
        "/usr/local/bin/{PLUGIN_NAME}"
    )))));
    assert!(invoked_as_plugin(Some(&argv0(&format!(
        "./{PLUGIN_NAME}"
    )))));
}

#[test]
fn the_binary_under_its_own_name_is_not_the_plugin() {
    assert!(!invoked_as_plugin(Some(&argv0("ostrel"))));
    assert!(!invoked_as_plugin(Some(&argv0("/usr/local/bin/ostrel"))));
}

#[test]
fn a_name_the_plugin_s_name_is_only_part_of_is_not_the_plugin() {
    assert!(!invoked_as_plugin(Some(&argv0(&format!(
        "not-{PLUGIN_NAME}"
    )))));
    assert!(!invoked_as_plugin(Some(&argv0(&format!(
        "{PLUGIN_NAME}-not"
    )))));
    assert!(!invoked_as_plugin(Some(&argv0(&format!(
        "/opt/{PLUGIN_NAME}/ostrel"
    )))));
}

#[test]
fn a_process_that_was_given_no_name_at_all_is_not_the_plugin() {
    assert!(!invoked_as_plugin(None));
    assert!(!invoked_as_plugin(Some(&argv0(""))));
}
