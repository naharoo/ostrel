use std::collections::BTreeMap;

use super::*;
use crate::test_support::{parse_section, section_error};
use crate::{CelExpression, ConfigDuration, SecretRef};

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
fn allow_all_authz_defaults_allow_every_call_serve_and_cancel() {
    assert_eq!(
        AuthzDefaults::allow_all(),
        AuthzDefaults {
            default_call: CelExpression::new("true"),
            default_serve: CelExpression::new("true"),
            default_cancel: CelExpression::new("true"),
        }
    );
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
    assert_eq!(
        section_error::<TokenIssuer>("issuer: i\naudiences: [a]\n").message(),
        "missing field `name`"
    );
    assert_eq!(
        section_error::<TokenIssuer>("name: n\naudiences: [a]\n").message(),
        "missing field `issuer`"
    );
    assert_eq!(
        section_error::<TokenIssuer>("name: n\nissuer: i\n").message(),
        "missing field `audiences`"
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
    for (algorithm, expected) in [
        (
            "HS256",
            "invalid value: string \"HS256\", expected one of `RS256`, `RS384`, `RS512`, `PS256`, `PS384`, `PS512`, `ES256`, `ES384`, `EdDSA`",
        ),
        (
            "HS384",
            "invalid value: string \"HS384\", expected one of `RS256`, `RS384`, `RS512`, `PS256`, `PS384`, `PS512`, `ES256`, `ES384`, `EdDSA`",
        ),
        (
            "HS512",
            "invalid value: string \"HS512\", expected one of `RS256`, `RS384`, `RS512`, `PS256`, `PS384`, `PS512`, `ES256`, `ES384`, `EdDSA`",
        ),
    ] {
        let error = section_error::<TokenIssuer>(&format!(
            "name: n\nissuer: i\naudiences: [a]\nalgorithms: [{algorithm}]\n"
        ));
        assert_eq!(error.message(), expected);
    }
}

#[test]
fn none_algorithm_is_rejected() {
    let error =
        section_error::<TokenIssuer>("name: n\nissuer: i\naudiences: [a]\nalgorithms: [none]\n");
    assert_eq!(
        error.message(),
        "invalid value: string \"none\", expected one of `RS256`, `RS384`, `RS512`, `PS256`, `PS384`, `PS512`, `ES256`, `ES384`, `EdDSA`"
    );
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
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: `client_secret` must not hold a secret inline; reference it with `client_secret_env` or `client_secret_file`"
    );
    assert_eq!(
        error.to_string(),
        "invalid value: map, expected a valid secret reference: `client_secret` must not hold a secret inline; reference it with `client_secret_env` or `client_secret_file`"
    );
}

#[test]
fn control_ui_login_requires_issuer_and_client_id() {
    assert_eq!(
        section_error::<ControlUiLogin>("client_id: ui\n").message(),
        "missing field `issuer`"
    );
    assert_eq!(
        section_error::<ControlUiLogin>("issuer: corp\n").message(),
        "missing field `client_id`"
    );
}

#[test]
fn control_cli_login_is_read() {
    let cli: ControlCliLogin = parse_section("issuer: corp\nclient_id: ostrel-cli\n");
    assert_eq!(
        cli,
        ControlCliLogin {
            issuer: "corp".to_owned(),
            client_id: "ostrel-cli".to_owned(),
            scopes: vec!["openid".to_owned()],
            audience: None,
        }
    );
}

#[test]
fn control_cli_login_reads_its_audience() {
    let cli: ControlCliLogin = parse_section(
        "issuer: corp\nclient_id: ostrel-cli\naudience: https://ostrel.acme.example/api\n",
    );

    assert_eq!(
        cli.audience.as_deref(),
        Some("https://ostrel.acme.example/api")
    );
}

#[test]
fn control_cli_login_reads_its_scopes() {
    let cli: ControlCliLogin =
        parse_section("issuer: corp\nclient_id: ostrel-cli\nscopes: [openid, offline_access]\n");

    assert_eq!(cli.scopes, ["openid", "offline_access"]);
}

#[test]
fn control_cli_login_survives_a_round_trip_through_its_canonical_form() {
    for text in [
        "issuer: corp\nclient_id: ostrel-cli\n",
        "issuer: corp\nclient_id: ostrel-cli\nscopes: [openid, offline_access]\n",
        "issuer: corp\nclient_id: ostrel-cli\naudience: https://ostrel.acme.example/api\n",
    ] {
        let cli: ControlCliLogin = parse_section(text);

        let written = serde_json::to_value(&cli).unwrap();
        let again: ControlCliLogin = serde_json::from_value(written.clone()).unwrap();

        assert_eq!(again, cli, "{written}");
        assert!(written.get("scopes").is_some(), "{written}");
    }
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

#[test]
fn the_verified_token_cache_holds_1024_tokens_by_default_and_is_off_at_zero() {
    let default: AuthConfig = parse_section("{}");
    let off: AuthConfig = parse_section("token_cache:\n  capacity: 0\n");

    assert_eq!(
        (default.token_cache.capacity, off.token_cache.capacity),
        (1024, 0)
    );
}
