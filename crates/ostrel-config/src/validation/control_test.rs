use crate::test_support::{valid_config, violation, violations};
use crate::{Condition, ViolationKind};

#[test]
fn enabled_ui_requires_public_url() {
    let mut config = valid_config();
    config.control.public_url = None;
    config.control.ui.enabled = true;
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
fn a_config_that_says_nothing_of_the_ui_needs_no_public_url() {
    let mut config = valid_config();
    config.control = crate::test_support::parse_section("{}");
    assert!(!config.control.ui.enabled);
    assert_eq!(config.control.public_url, None);
    assert_eq!(violations(&config), []);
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
