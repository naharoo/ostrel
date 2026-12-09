use std::path::PathBuf;

use super::*;
use crate::test_support::{parse_section, section_error};
use crate::{ConfigDuration, SecretRef};

#[test]
fn control_defaults_match_the_spec() {
    let control: ControlConfig = parse_section("{}");
    assert_eq!(control.bind.to_string(), "0.0.0.0:7790");
    assert_eq!(control.public_url, None);
    assert_eq!(control.ui, UiConfig { enabled: false });
    assert_eq!(
        control.mcp,
        McpConfig {
            enabled: true,
            allow_writes: false
        }
    );
    assert_eq!(
        control.session,
        ControlSessionConfig {
            cookie_key: None,
            ttl: ConfigDuration::from_hours(8)
        }
    );
}

#[test]
fn ui_is_enabled_only_when_the_config_says_so() {
    for (yaml, enabled) in [
        ("{}", false),
        ("ui: {}", false),
        ("ui: { enabled: false }", false),
        ("ui: { enabled: true }", true),
    ] {
        let control: ControlConfig = parse_section(yaml);
        assert_eq!(control.ui, UiConfig { enabled }, "{yaml}");
    }
}

#[test]
fn session_cookie_key_is_a_secret_reference() {
    let control: ControlConfig =
        parse_section("session: { cookie_key_file: /run/cookie, ttl: 1h }\n");
    assert_eq!(
        control.session,
        ControlSessionConfig {
            cookie_key: Some(SecretRef::File(PathBuf::from("/run/cookie"))),
            ttl: ConfigDuration::from_hours(1)
        }
    );
}

#[test]
fn inline_cookie_key_is_rejected() {
    let error = section_error::<ControlConfig>("session:\n  cookie_key: c2VjcmV0\n");
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: `cookie_key` must not hold a secret inline; reference it with `cookie_key_env` or `cookie_key_file`"
    );
    assert_eq!(
        error.to_string(),
        "line 1, column 1: invalid value: map, expected a valid secret reference: `cookie_key` must not hold a secret inline; reference it with `cookie_key_env` or `cookie_key_file`"
    );
}

#[test]
fn cookie_key_with_both_env_and_file_is_rejected() {
    let error =
        section_error::<ControlConfig>("session: { cookie_key_env: K, cookie_key_file: /k }\n");
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: set exactly one of `cookie_key_env` and `cookie_key_file`, not both"
    );
}

#[test]
fn control_bind_and_public_url_are_read() {
    let control: ControlConfig = parse_section(
        "bind: 127.0.0.1:8000\npublic_url: https://ostrel-control.example\nui: { enabled: false }\n",
    );
    assert_eq!(control.bind.to_string(), "127.0.0.1:8000");
    assert_eq!(
        control.public_url.as_deref(),
        Some("https://ostrel-control.example")
    );
    assert!(!control.ui.enabled);
}
