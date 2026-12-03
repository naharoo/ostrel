use std::collections::BTreeMap;

use super::*;
use crate::test_support::{parse_section, section_error};
use crate::{CelExpression, ConfigDuration, SecretRef, SecretReferenceError};

#[test]
fn auth_sections_are_absent_by_default() {
    let auth: AuthConfig = parse_section("{}");
    assert_eq!(auth.client, None);
    assert_eq!(auth.user, None);
    assert_eq!(auth.control, None);
}

#[test]
fn authz_defaults_deny_call_and_serve() {
    let authz: AuthzDefaults = parse_section("{}");
    assert_eq!(authz.default_call, CelExpression::new("false"));
    assert_eq!(authz.default_serve, CelExpression::new("false"));
}

#[test]
fn authz_default_cancel_allows_the_creating_client_or_same_scope() {
    let authz: AuthzDefaults = parse_section("{}");
    assert_eq!(
        authz.default_cancel,
        CelExpression::new(
            "(caller.client.id != \"\" && caller.client.id == call.client_id) || (caller.scope != \"\" && caller.scope == call.scope)"
        )
    );
}

#[test]
fn cel_limits_defaults_match_the_spec() {
    let cel: CelLimitsConfig = parse_section("{}");
    assert_eq!(
        cel,
        CelLimitsConfig {
            max_expression_length: 4096,
            max_cost: 100_000,
            eval_timeout: ConfigDuration::from_millis(10)
        }
    );
}

#[test]
fn user_issuer_defaults_match_the_spec() {
    let issuer: TokenIssuer =
        parse_section("name: kc\nissuer: https://kc\naudiences: [ostrel-api]\n");
    assert_eq!(
        issuer,
        TokenIssuer {
            name: "kc".to_owned(),
            issuer: "https://kc".to_owned(),
            jwks_uri: None,
            audiences: vec!["ostrel-api".to_owned()],
            algorithms: vec![
                SigningAlgorithm::Rs256,
                SigningAlgorithm::Ps256,
                SigningAlgorithm::Es256,
                SigningAlgorithm::EdDsa
            ],
            clock_skew: ConfigDuration::from_secs(30),
            attributes: BTreeMap::new(),
            required_attributes: Vec::new(),
        }
    );
}

#[test]
fn user_issuer_requires_name_issuer_and_audiences() {
    assert!(
        section_error::<TokenIssuer>("issuer: i\naudiences: [a]\n")
            .message()
            .contains("missing field `name`")
    );
    assert!(
        section_error::<TokenIssuer>("name: n\naudiences: [a]\n")
            .message()
            .contains("missing field `issuer`")
    );
    assert!(
        section_error::<TokenIssuer>("name: n\nissuer: i\n")
            .message()
            .contains("missing field `audiences`")
    );
}

#[test]
fn every_asymmetric_algorithm_is_accepted() {
    let issuer: TokenIssuer = parse_section(
        "name: n\nissuer: i\naudiences: [a]\nalgorithms: [RS256, RS384, RS512, PS256, PS384, PS512, ES256, ES384, EdDSA]\n",
    );
    assert_eq!(issuer.algorithms.len(), 9);
}

#[test]
fn hmac_algorithms_are_rejected() {
    for algorithm in ["HS256", "HS384", "HS512"] {
        let error = section_error::<TokenIssuer>(&format!(
            "name: n\nissuer: i\naudiences: [a]\nalgorithms: [{algorithm}]\n"
        ));
        assert!(error.message().contains(algorithm), "{error}");
    }
}

#[test]
fn none_algorithm_is_rejected() {
    let error =
        section_error::<TokenIssuer>("name: n\nissuer: i\naudiences: [a]\nalgorithms: [none]\n");
    assert!(error.message().contains("none"), "{error}");
}

#[test]
fn user_attribute_mappings_are_cel_expressions() {
    let issuer: TokenIssuer = parse_section(
        "name: n\nissuer: i\naudiences: [a]\nattributes: { subject: claims.sub, scopes: \"claims.scope.split(' ')\" }\nrequired_attributes: [subject]\n",
    );
    assert_eq!(
        issuer.attributes.get("subject"),
        Some(&CelExpression::new("claims.sub"))
    );
    assert_eq!(
        issuer.attributes.get("scopes"),
        Some(&CelExpression::new("claims.scope.split(' ')"))
    );
    assert_eq!(issuer.required_attributes, ["subject"]);
}

#[test]
fn user_jwks_defaults_match_the_spec() {
    let user: UserAuthConfig = parse_section("{}");
    assert_eq!(user.issuers, []);
    assert_eq!(
        user.jwks,
        JwksConfig {
            refresh_interval: ConfigDuration::from_mins(10),
            min_refetch_interval: ConfigDuration::from_secs(30),
            fetch_timeout: ConfigDuration::from_secs(5),
        }
    );
}

#[test]
fn control_roles_are_absent_by_default() {
    let control: ControlAuthConfig = parse_section("{}");
    assert_eq!(
        control.roles,
        ControlRoles {
            viewer: None,
            operator: None,
            admin: None
        }
    );
    assert_eq!(control.ui, None);
    assert_eq!(control.cli, None);
}

#[test]
fn control_ui_login_defaults_and_secret_reference() {
    let ui: ControlUiLogin = parse_section(
        "issuer: corp\nclient_id: ostrel-ui\nclient_secret_env: OSTREL_UI_CLIENT_SECRET\n",
    );
    assert_eq!(
        ui,
        ControlUiLogin {
            issuer: "corp".to_owned(),
            client_id: "ostrel-ui".to_owned(),
            client_secret: Some(SecretRef::Env("OSTREL_UI_CLIENT_SECRET".to_owned())),
            scopes: vec!["openid".to_owned()],
            redirect_path: "/ui/auth/callback".to_owned(),
        }
    );
}

#[test]
fn inline_control_ui_client_secret_is_rejected() {
    let error =
        section_error::<ControlUiLogin>("issuer: corp\nclient_id: ui\nclient_secret: s3cr3t\n");
    assert!(
        error.message().contains(
            &SecretReferenceError::Inline {
                secret: "client_secret"
            }
            .to_string()
        ),
        "{error}"
    );
    assert!(!error.to_string().contains("s3cr3t"), "{error}");
}

#[test]
fn control_ui_login_requires_issuer_and_client_id() {
    assert!(
        section_error::<ControlUiLogin>("client_id: ui\n")
            .message()
            .contains("missing field `issuer`")
    );
    assert!(
        section_error::<ControlUiLogin>("issuer: corp\n")
            .message()
            .contains("missing field `client_id`")
    );
}

#[test]
fn control_cli_login_is_read() {
    let cli: ControlCliLogin = parse_section("issuer: corp\nclient_id: ostrel-cli\n");
    assert_eq!(
        cli,
        ControlCliLogin {
            issuer: "corp".to_owned(),
            client_id: "ostrel-cli".to_owned()
        }
    );
}

#[test]
fn signing_algorithms_are_named_as_in_jws() {
    crate::test_support::assert_named(
        SigningAlgorithm::ALL,
        SigningAlgorithm::name,
        &[
            "RS256", "RS384", "RS512", "PS256", "PS384", "PS512", "ES256", "ES384", "EdDSA",
        ],
    );
}
