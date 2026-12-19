use std::time::Duration;

use ostrel_auth::client::AccessTokenError;
use ostrel_gateway_proto::identifiers::Ts;

use super::*;
use crate::test_support::{
    LOCAL_START_MICROS, access_token, client_auth, open_client_auth, system_time,
};

/// The fifteen minutes an access token of the test cluster lives.
const TOKEN_TTL: Duration = Duration::from_mins(15);

fn issued_at() -> SystemTime {
    system_time(Ts::try_from(LOCAL_START_MICROS).expect("the test instant is valid"))
}

/// The Session's token, as its `Hello` authenticated it.
fn authenticated(client_id: &str, at: SystemTime) -> SessionToken {
    let auth = client_auth();
    let token = access_token(client_id, at);
    let client = auth
        .validate_access_token(&token, at)
        .expect("the test token is valid");
    SessionToken::new(&client)
}

#[test]
fn a_session_knows_the_client_it_authenticated_as_and_when_its_token_expires() {
    let token = authenticated("orders-app", issued_at());

    assert_eq!(token.client().id, "orders-app");
    assert_eq!(token.expires_at(), issued_at() + TOKEN_TTL);
}

#[test]
fn a_session_stays_authenticated_until_its_token_expires() {
    let token = authenticated("orders-app", issued_at());

    assert_eq!(token.check(issued_at()), Ok(()));
    assert_eq!(
        token.check(issued_at() + TOKEN_TTL - Duration::from_micros(1)),
        Ok(())
    );
}

#[test]
fn a_session_whose_token_expired_is_no_longer_authenticated() {
    let token = authenticated("orders-app", issued_at());
    let expires_at = issued_at() + TOKEN_TTL;

    assert_eq!(
        token.check(expires_at),
        Err(Unauthenticated::TokenExpired { expires_at })
    );
    assert_eq!(
        token.check(expires_at + Duration::from_secs(1)),
        Err(Unauthenticated::TokenExpired { expires_at })
    );
}

#[test]
fn a_token_renewed_before_expiry_keeps_the_session() {
    let auth = client_auth();
    let token = authenticated("orders-app", issued_at());
    let renewed_at = issued_at() + TOKEN_TTL - Duration::from_secs(60);
    let fresh = access_token("orders-app", renewed_at);

    let renewed = token
        .renew(&fresh, &auth, renewed_at)
        .expect("a fresh token of the same client renews the Session");

    assert_eq!(renewed.client().id, "orders-app");
    assert_eq!(renewed.expires_at(), renewed_at + TOKEN_TTL);
    assert_eq!(
        renewed.check(renewed_at + TOKEN_TTL - Duration::from_micros(1)),
        Ok(())
    );
}

#[test]
fn a_token_that_does_not_validate_closes_the_session() {
    let auth = client_auth();
    let token = authenticated("orders-app", issued_at());
    let renewed_at = issued_at() + Duration::from_secs(60);

    let refused = token.renew("not-a-token", &auth, renewed_at);

    assert!(
        matches!(
            &refused,
            Err(Unauthenticated::TokenInvalid(AccessTokenError::Jws(_)))
        ),
        "{refused:?}"
    );
}

#[test]
fn a_token_of_another_client_closes_the_session() {
    let auth = client_auth();
    let token = authenticated("orders-app", issued_at());
    let renewed_at = issued_at() + Duration::from_secs(60);
    let other = access_token("billing-app", renewed_at);

    assert_eq!(
        token.renew(&other, &auth, renewed_at),
        Err(Unauthenticated::AnotherClient {
            expected: "orders-app".to_owned(),
            found: "billing-app".to_owned(),
        })
    );
}

#[test]
fn a_token_not_renewed_by_expiry_closes_the_session_for_good() {
    let auth = client_auth();
    let token = authenticated("orders-app", issued_at());
    let expires_at = issued_at() + TOKEN_TTL;
    let fresh = access_token("orders-app", expires_at);

    assert_eq!(
        token.renew(&fresh, &auth, expires_at),
        Err(Unauthenticated::TokenExpired { expires_at })
    );
}

#[test]
fn an_expired_token_is_refused_before_the_renewing_one_is_read() {
    let auth = client_auth();
    let token = authenticated("orders-app", issued_at());
    let expires_at = issued_at() + TOKEN_TTL;

    assert_eq!(
        token.renew("not-a-token", &auth, expires_at),
        Err(Unauthenticated::TokenExpired { expires_at })
    );
}

#[test]
fn a_hello_with_a_valid_token_authenticates_as_its_client() {
    let token = access_token("orders-app", issued_at());

    let session = SessionToken::authenticate(Some(&token), &client_auth(), issued_at());

    assert_eq!(
        session.map(|token| (token.client().id.clone(), token.expires_at())),
        Ok(("orders-app".to_owned(), issued_at() + TOKEN_TTL))
    );
}

#[test]
fn a_hello_with_a_token_no_client_issued_is_refused_with_the_reason() {
    let auth = client_auth();
    let reason = auth
        .validate_access_token("not-a-token", issued_at())
        .expect_err("the token is not valid");

    let session = SessionToken::authenticate(Some("not-a-token"), &auth, issued_at());

    assert_eq!(session, Err(Rejection::ClientTokenInvalid(reason)));
}

#[test]
fn a_hello_without_a_token_is_refused_where_the_cluster_authenticates_clients() {
    let session = SessionToken::authenticate(None, &client_auth(), issued_at());

    assert_eq!(session, Err(Rejection::ClientTokenMissing));
}

#[test]
fn a_hello_without_a_token_is_the_client_dev_where_the_cluster_is_open() {
    let session = SessionToken::authenticate(None, &open_client_auth(), issued_at());

    assert_eq!(
        session.map(|token| token.client().id.clone()),
        Ok("dev".to_owned())
    );
}
