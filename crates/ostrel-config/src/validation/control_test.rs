use crate::test_support::{valid_config, violation, violations};
use crate::{Condition, ViolationKind};

#[test]
fn enabled_ui_requires_public_url() {
    let mut config = valid_config();
    config.control.public_url = None;
    config.control.ui.enabled = true;
    config.auth.control = Some(crate::test_support::parse_section(
        "issuers:\n  - name: corp\n    issuer: https://login.acme.com\n    audiences: [ostrel-control]\n    \nui: { issuer: corp, client_id: ostrel-ui }\n",
    ));
    config.control.session.cookie_key = Some(crate::SecretRef::Env("OSTREL_COOKIE_KEY".to_owned()));
    assert_eq!(
        violations(&config),
        violation(
            "control.public_url",
            ViolationKind::Required {
                when: Condition::UiEnabled
            }
        )
    );
}

#[test]
fn disabled_ui_needs_no_public_url() {
    let mut config = valid_config();
    config.control.public_url = None;
    config.control.ui.enabled = false;
    assert_eq!(violations(&config), []);
}

#[test]
fn a_config_that_says_nothing_of_the_ui_serves_it() {
    let mut config = valid_config();
    config.control = crate::test_support::parse_section("{}");
    assert!(config.control.ui.enabled);
    assert_eq!(config.control.public_url, None);
}

fn with_control_auth(extra: &str, control: &str) -> crate::ClusterConfig {
    let mut config = valid_config();
    config.control = crate::test_support::parse_section(control);
    config.auth = crate::test_support::parse_section(&format!(
        "client:\n  issuer: https://ostrel.example.com\n  signing_keys_env: OSTREL_SIGNING_KEYS\ncontrol:\n  issuers:\n    - name: corp\n      issuer: https://login.acme.com\n      audiences: [ostrel-control]\n{extra}"
    ));
    config
}

fn required_by_the_ui(key: &str) -> (String, ViolationKind) {
    (
        key.to_owned(),
        ViolationKind::Required {
            when: Condition::UiEnabled,
        },
    )
}

#[test]
fn a_node_whose_control_port_asks_a_token_and_says_nothing_of_the_ui_is_refused_for_each_key_the_ui_needs()
 {
    let config = with_control_auth("", "{}");

    assert_eq!(
        violations(&config),
        [
            required_by_the_ui("control.public_url"),
            required_by_the_ui("control.session.cookie_key"),
            required_by_the_ui("auth.control.ui"),
        ]
    );
}

#[test]
fn a_node_that_turns_the_ui_off_needs_none_of_those_keys() {
    let config = with_control_auth("", "ui: { enabled: false }\n");

    assert_eq!(violations(&config), []);
}

#[test]
fn a_node_with_all_three_keys_is_valid() {
    let config = with_control_auth(
        "  ui: { issuer: corp, client_id: ostrel-ui }\n",
        "public_url: https://ostrel.example.com\nsession: { cookie_key_env: OSTREL_COOKIE_KEY }\n",
    );

    assert_eq!(violations(&config), []);
}

#[test]
fn the_keys_the_ui_needs_are_named_one_at_a_time() {
    let only_session_missing = with_control_auth(
        "  ui: { issuer: corp, client_id: ostrel-ui }\n",
        "public_url: https://ostrel.example.com\n",
    );
    let only_login_missing = with_control_auth(
        "",
        "public_url: https://ostrel.example.com\nsession: { cookie_key_env: OSTREL_COOKIE_KEY }\n",
    );

    assert_eq!(
        violations(&only_session_missing),
        [required_by_the_ui("control.session.cookie_key")]
    );
    assert_eq!(
        violations(&only_login_missing),
        [required_by_the_ui("auth.control.ui")]
    );
}

#[test]
fn a_dev_node_that_asks_no_sign_in_needs_none_of_them() {
    let config = with_control_auth("", "{}");

    assert!(
        config
            .validate_for(crate::UserTokens::ReadUnverified)
            .is_ok()
    );
}

#[test]
fn the_condition_says_the_way_out() {
    assert_eq!(
        Condition::UiEnabled.to_string(),
        "`control.ui.enabled` is true, which is its default: set it to false to serve no UI"
    );
}

#[test]
fn enabled_ui_with_a_public_url_is_valid() {
    let mut config = valid_config();
    config.control.ui.enabled = true;
    config.control.public_url = Some("https://ostrel.example.com".to_owned());
    assert_eq!(violations(&config), []);
}

#[test]
fn rejects_public_url_that_is_not_an_absolute_http_url() {
    for url in ["ostrel.example.com", "ftp://ostrel.example.com", "https://"] {
        let mut config = valid_config();
        config.control.public_url = Some(url.to_owned());
        assert_eq!(
            violations(&config),
            violation("control.public_url", ViolationKind::InvalidUrl),
            "{url}"
        );
    }
}

#[test]
fn public_url_is_checked_even_with_ui_disabled() {
    let mut config = valid_config();
    config.control.ui.enabled = false;
    config.control.public_url = Some(String::new());
    assert_eq!(
        violations(&config),
        violation("control.public_url", ViolationKind::InvalidUrl)
    );
}

#[test]
fn a_dev_node_serves_the_ui_with_no_public_url_because_it_asks_no_sign_in() {
    let mut config = valid_config();
    config.control.public_url = None;
    config.control.ui.enabled = true;

    assert_eq!(
        config
            .validate_for(crate::UserTokens::ReadUnverified)
            .map_err(|found| found.violations().to_vec()),
        Ok(())
    );
}

fn with_ui(public_url: &str, redirect_path: &str) -> crate::ClusterConfig {
    with_control_auth(
        &format!(
            "  ui: {{ issuer: corp, client_id: ostrel-ui, redirect_path: \"{redirect_path}\" }}\n"
        ),
        &format!("public_url: {public_url}\nsession: {{ cookie_key_env: OSTREL_COOKIE_KEY }}\n"),
    )
}

#[test]
fn a_plain_http_public_url_off_this_machine_is_refused_where_people_sign_in() {
    for url in [
        "http://ostrel.corp:9090",
        "http://10.0.0.5",
        "http://[2001:db8::1]:7790",
    ] {
        assert_eq!(
            violations(&with_ui(url, "/ui/auth/callback")),
            violation("control.public_url", ViolationKind::PlainHttpOffThisMachine),
            "{url}"
        );
    }
}

#[test]
fn a_public_url_on_this_machine_or_over_https_is_accepted_for_sign_in() {
    for url in [
        "http://localhost:7790",
        "http://127.0.0.1:7790",
        "http://[::1]:7790",
        "https://ostrel.corp",
    ] {
        assert_eq!(violations(&with_ui(url, "/ui/auth/callback")), [], "{url}");
    }
}

#[test]
fn a_plain_http_public_url_is_accepted_where_no_one_signs_in() {
    let config = with_control_auth(
        "",
        "public_url: http://ostrel.corp:9090\nui: { enabled: false }\n",
    );

    assert_eq!(violations(&config), []);
}

#[test]
fn a_callback_path_the_ui_cannot_take_is_refused() {
    for path in [
        "/ui/calls",
        "/ui/",
        "/ui/signin",
        "/ui/contracts/check",
        "/ui/assets/x.js",
        "/ui/{id}",
        "/ui/a*",
        "/elsewhere",
        "/ui/a?b",
    ] {
        assert_eq!(
            violations(&with_ui("https://ostrel.corp", path)),
            violation(
                "auth.control.ui.redirect_path",
                ViolationKind::UnservableRedirectPath
            ),
            "{path}"
        );
    }
}

#[test]
fn a_callback_path_of_its_own_under_the_ui_is_accepted() {
    for path in ["/ui/auth/callback", "/ui/oidc/return"] {
        assert_eq!(
            violations(&with_ui("https://ostrel.corp", path)),
            [],
            "{path}"
        );
    }
}
