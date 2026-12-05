use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use ostrel_auth::cel::{Attributes, ClientIdentity};
use ostrel_auth::client::{AccessTokenError, ClientLookupError};
use ostrel_auth::tenancy::TenantExpression;
use ostrel_config::{CelExpression, TenancyConfig};

use super::*;
use crate::admission::CallerAuth;
use crate::test_support::{
    LOCAL_START_MICROS, access_token, authz_defaults, cel_compiler, client_auth, listener,
    open_client_auth, system_time, tenant_expression,
};

fn now() -> SystemTime {
    system_time(ostrel_proto::identifiers::Ts::try_from(LOCAL_START_MICROS).unwrap())
}

fn auth() -> CallerAuth {
    CallerAuth {
        client_auth: client_auth(),
        tenant: tenant_expression(),
        authz_defaults: authz_defaults(),
    }
}

fn open_auth() -> CallerAuth {
    CallerAuth {
        client_auth: open_client_auth(),
        tenant: tenant_expression(),
        authz_defaults: authz_defaults(),
    }
}

fn token(client_id: &str) -> String {
    access_token(client_id, now())
}

fn orders_app() -> ClientIdentity {
    ClientIdentity {
        id: "orders-app".to_owned(),
        labels: BTreeMap::from([("tenant".to_owned(), "acme".to_owned())]),
    }
}

#[test]
fn a_valid_client_token_identifies_the_client_and_its_tenant() {
    let caller = identify_caller(
        &listener("internal"),
        Some(&token("orders-app")),
        None,
        &auth(),
        now(),
    );

    assert_eq!(
        caller,
        Ok(Caller {
            client: orders_app(),
            user: Attributes::default(),
            tenant: "acme".to_owned(),
        })
    );
}

#[test]
fn a_client_without_a_tenant_label_has_the_empty_tenant() {
    let caller = identify_caller(
        &listener("internal"),
        Some(&token("billing-app")),
        None,
        &auth(),
        now(),
    );

    assert_eq!(caller.map(|caller| caller.tenant), Ok(String::new()));
}

#[test]
fn a_listener_requiring_client_auth_rejects_a_call_without_a_client_token() {
    assert_eq!(
        identify_caller(&listener("internal"), None, None, &auth(), now()),
        Err(Rejection::ClientTokenMissing)
    );
}

#[test]
fn a_client_token_that_does_not_verify_is_rejected_with_the_reason() {
    let auth = auth();
    let reason = auth
        .client_auth
        .validate_access_token("not-a-token", now())
        .unwrap_err();

    assert_eq!(
        identify_caller(
            &listener("internal"),
            Some("not-a-token"),
            None,
            &auth,
            now()
        ),
        Err(Rejection::ClientTokenInvalid(reason))
    );
}

#[test]
fn a_token_of_a_disabled_client_is_rejected() {
    assert_eq!(
        identify_caller(
            &listener("internal"),
            Some(&token("retired-app")),
            None,
            &auth(),
            now()
        ),
        Err(Rejection::ClientTokenInvalid(AccessTokenError::Client(
            ClientLookupError::ClientDisabled {
                client_id: "retired-app".to_owned()
            }
        )))
    );
}

#[test]
fn an_expired_client_token_is_rejected() {
    let issued = now() - Duration::from_secs(3600);
    let expired = access_token("orders-app", issued);
    let auth = auth();
    let reason = auth
        .client_auth
        .validate_access_token(&expired, now())
        .unwrap_err();

    assert_eq!(
        identify_caller(&listener("internal"), Some(&expired), None, &auth, now()),
        Err(Rejection::ClientTokenInvalid(reason))
    );
}

#[test]
fn a_client_token_is_checked_before_the_user_token() {
    assert_eq!(
        identify_caller(
            &listener("internal"),
            None,
            Some("user.jwt"),
            &auth(),
            now()
        ),
        Err(Rejection::ClientTokenMissing)
    );
}

#[test]
fn a_user_token_is_rejected_because_user_auth_is_not_supported_yet() {
    let rejected = ["internal", "anonymous"].map(|name| {
        identify_caller(
            &listener(name),
            Some(&token("orders-app")),
            Some("user.jwt"),
            &auth(),
            now(),
        )
    });

    assert_eq!(
        rejected,
        [
            Err(Rejection::UserTokenUnsupported),
            Err(Rejection::UserTokenUnsupported)
        ]
    );
}

#[test]
fn a_listener_without_client_auth_requires_a_user_token() {
    assert_eq!(
        identify_caller(&listener("anonymous"), None, None, &auth(), now()),
        Err(Rejection::UserTokenRequired)
    );
}

#[test]
fn a_listener_without_client_auth_still_requires_a_user_token_from_an_authenticated_client() {
    assert_eq!(
        identify_caller(
            &listener("anonymous"),
            Some(&token("orders-app")),
            None,
            &auth(),
            now()
        ),
        Err(Rejection::UserTokenRequired)
    );
}

#[test]
fn a_listener_without_client_auth_still_rejects_a_client_token_that_does_not_verify() {
    let auth = auth();
    let reason = auth
        .client_auth
        .validate_access_token("not-a-token", now())
        .unwrap_err();

    assert_eq!(
        identify_caller(
            &listener("anonymous"),
            Some("not-a-token"),
            None,
            &auth,
            now()
        ),
        Err(Rejection::ClientTokenInvalid(reason))
    );
}

#[test]
fn a_tenant_expression_that_fails_rejects_the_call() {
    let strict = TenantExpression::compile(
        &cel_compiler(),
        &TenancyConfig {
            tenant: CelExpression::new("client.labels['tenant']"),
        },
    )
    .unwrap();
    let billing = ClientIdentity {
        id: "billing-app".to_owned(),
        labels: BTreeMap::new(),
    };
    let reason = strict
        .resolve(&billing, &Attributes::default())
        .unwrap_err();
    let auth = CallerAuth {
        tenant: strict,
        ..auth()
    };

    assert_eq!(
        identify_caller(
            &listener("internal"),
            Some(&token("billing-app")),
            None,
            &auth,
            now()
        ),
        Err(Rejection::TenantUnresolved(reason))
    );
}

#[test]
fn an_open_auth_admits_a_call_without_a_client_token_as_the_client_dev() {
    assert_eq!(
        identify_caller(&listener("internal"), None, None, &open_auth(), now()),
        Ok(Caller {
            client: ClientIdentity {
                id: "dev".to_owned(),
                labels: BTreeMap::new(),
            },
            user: Attributes::default(),
            tenant: String::new(),
        })
    );
}

#[test]
fn an_open_auth_identifies_the_client_of_a_token_it_signed_without_a_registry() {
    let auth = open_auth();
    let issued = access_token("orders-app", now());

    assert_eq!(
        identify_caller(&listener("internal"), Some(&issued), None, &auth, now())
            .map(|caller| caller.client.id),
        Ok("orders-app".to_owned())
    );
}

#[test]
fn an_open_auth_still_rejects_a_client_token_that_does_not_verify() {
    let auth = open_auth();
    let reason = auth
        .client_auth
        .validate_access_token("not-a-token", now())
        .unwrap_err();

    assert_eq!(
        identify_caller(
            &listener("internal"),
            Some("not-a-token"),
            None,
            &auth,
            now()
        ),
        Err(Rejection::ClientTokenInvalid(reason))
    );
}

#[test]
fn an_open_auth_does_not_excuse_a_listener_without_client_auth_from_the_user_token() {
    assert_eq!(
        identify_caller(&listener("anonymous"), None, None, &open_auth(), now()),
        Err(Rejection::UserTokenRequired)
    );
}
