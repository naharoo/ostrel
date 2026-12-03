use ostrel_auth::cel::{
    AttributeValue, Attributes, CelEnvironment, ClientIdentity, DEFAULT_SCOPE_EXPRESSION,
    RequestSchema, Variables,
};
use ostrel_config::{AuthzDefaults, TenancyConfig};

use crate::support::{attributes, client, compiler, op, text};

fn default_tenant_expression() -> String {
    TenancyConfig::default().tenant.as_str().to_owned()
}

fn tenant(client: &ClientIdentity, user: &Attributes) -> String {
    compiler()
        .compile_config_expression::<String>(CelEnvironment::Tenant, &default_tenant_expression())
        .unwrap()
        .evaluate(&Variables::Tenancy { client, user })
        .unwrap()
}

fn scope(client: &ClientIdentity, user: &Attributes, tenant: &str) -> String {
    let op = op();
    compiler()
        .compile_contract_expression::<String>(CelEnvironment::Scope, DEFAULT_SCOPE_EXPRESSION)
        .unwrap()
        .evaluate(&Variables::Scope {
            client,
            user,
            tenant,
            op: &op,
        })
        .unwrap()
}

#[test]
fn default_tenant_expression_compiles() {
    let compiled = compiler()
        .compile_config_expression::<String>(CelEnvironment::Tenant, &default_tenant_expression())
        .unwrap();

    assert_eq!(compiled.source(), default_tenant_expression().as_str());
    assert_eq!(compiled.environment(), &CelEnvironment::Tenant);
}

#[test]
fn default_tenant_prefers_the_user_tenant() {
    let user = attributes(&[("tenant", text("from-user"))]);
    assert_eq!(
        tenant(&client("c", &[("tenant", "from-label")]), &user),
        "from-user"
    );
}

#[test]
fn default_tenant_falls_back_to_the_client_label() {
    assert_eq!(
        tenant(
            &client("c", &[("tenant", "from-label")]),
            &Attributes::default()
        ),
        "from-label"
    );
}

#[test]
fn default_tenant_is_empty_without_user_tenant_or_label() {
    assert_eq!(tenant(&client("c", &[]), &Attributes::default()), "");
}

#[test]
fn default_scope_expression_compiles_as_a_contract_expression() {
    let compiled = compiler()
        .compile_contract_expression::<String>(CelEnvironment::Scope, DEFAULT_SCOPE_EXPRESSION)
        .unwrap();

    assert_eq!(compiled.source(), DEFAULT_SCOPE_EXPRESSION);
    assert_eq!(compiled.environment(), &CelEnvironment::Scope);
}

#[test]
fn default_scope_is_the_user_qualified_by_issuer() {
    let user = attributes(&[("issuer", text("https://kc")), ("subject", text("alice"))]);
    assert_eq!(
        scope(&client("c", &[]), &user, "acme"),
        "user:https://kc|alice"
    );
}

#[test]
fn default_scope_falls_back_to_the_tenant() {
    assert_eq!(
        scope(&client("c", &[]), &Attributes::default(), "acme"),
        "tenant:acme"
    );
}

#[test]
fn default_scope_falls_back_to_the_client() {
    assert_eq!(
        scope(&client("c", &[]), &Attributes::default(), ""),
        "client:c"
    );
}

#[test]
fn default_scope_is_anonymous_without_any_identity() {
    assert_eq!(scope(&client("", &[]), &Attributes::default(), ""), "");
}

#[test]
fn default_scope_ignores_attributes_other_than_subject() {
    let user = attributes(&[(
        "roles",
        AttributeValue::StringList(vec!["admin".to_owned()]),
    )]);
    assert_eq!(scope(&client("c", &[]), &user, ""), "client:c");
}

#[test]
fn default_call_rule_compiles_without_a_request_schema() {
    let defaults = AuthzDefaults::default();
    let environment = CelEnvironment::AuthzCall(RequestSchema::Unavailable);
    let compiled = compiler()
        .compile_config_expression::<bool>(environment.clone(), defaults.default_call.as_str())
        .unwrap();

    assert_eq!(compiled.source(), defaults.default_call.as_str());
    assert_eq!(compiled.environment(), &environment);
}

#[test]
fn default_serve_rule_compiles() {
    let defaults = AuthzDefaults::default();
    let compiled = compiler()
        .compile_config_expression::<bool>(
            CelEnvironment::AuthzServe,
            defaults.default_serve.as_str(),
        )
        .unwrap();

    assert_eq!(compiled.source(), defaults.default_serve.as_str());
    assert_eq!(compiled.environment(), &CelEnvironment::AuthzServe);
}

#[test]
fn default_cancel_rule_compiles() {
    let defaults = AuthzDefaults::default();
    let compiled = compiler()
        .compile_config_expression::<bool>(
            CelEnvironment::AuthzCancel,
            defaults.default_cancel.as_str(),
        )
        .unwrap();

    assert_eq!(compiled.source(), defaults.default_cancel.as_str());
    assert_eq!(compiled.environment(), &CelEnvironment::AuthzCancel);
}
