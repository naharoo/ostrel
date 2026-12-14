use super::*;

use std::ffi::OsString;

use ostrel_config::SecretSource;

fn source_of<'a>(
    env: &'a dyn Fn(&str) -> Option<OsString>,
    read_file: &'a dyn Fn(&std::path::Path) -> std::io::Result<Vec<u8>>,
) -> SecretSource<'a> {
    SecretSource {
        env_var: env,
        read_file,
    }
}

fn no_files(_: &std::path::Path) -> std::io::Result<Vec<u8>> {
    Err(std::io::Error::other("no files"))
}

fn token_with(env: &dyn Fn(&str) -> Option<OsString>) -> Option<Token> {
    EnvironmentToken::new(&source_of(env, &no_files)).token()
}

#[test]
fn the_token_is_what_the_environment_variable_holds() {
    let token = token_with(&|name| (name == "OSTREL_TOKEN").then(|| OsString::from("abc.def")));

    assert_eq!(token.as_ref().map(Token::bearer), Some("abc.def"));
}

#[test]
fn the_variable_is_named_ostrel_token() {
    assert_eq!(TOKEN_VAR, "OSTREL_TOKEN");
    assert_eq!(SERVER_VAR, "OSTREL_CONTROL_URL");
}

#[test]
fn a_token_held_under_the_old_name_is_not_read() {
    let token = token_with(&|name| (name == "OSTREL_CONTROL_TOKEN").then(|| OsString::from("old")));

    assert!(token.is_none());
}

#[test]
fn no_variable_is_no_token() {
    assert!(token_with(&|_| None).is_none());
}

#[test]
fn an_empty_variable_is_no_token() {
    assert!(token_with(&|_| Some(OsString::new())).is_none());
}

#[cfg(unix)]
#[test]
fn a_variable_that_is_not_text_is_no_token() {
    use std::os::unix::ffi::OsStringExt as _;

    assert!(token_with(&|_| Some(OsString::from_vec(vec![0xff, 0xfe]))).is_none());
}

#[test]
fn a_token_is_never_printed_by_debug() {
    let token = token_with(&|_| Some(OsString::from("super-secret-value"))).expect("a token");

    assert_eq!(format!("{token:?}"), "Token(<redacted>)");
    assert_eq!(format!("{token:#?}"), "Token(<redacted>)");
}
