use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::redirect::Policy;
use reqwest::{Client, Response, StatusCode};
use ring::digest::{SHA256, digest};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde_json::{Value, json};

use super::*;

const NOW: u64 = 1_800_000_000;
const REDIRECT: &str = "https://ostrel.acme.com/ui/auth/callback";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

fn now() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(NOW)
}

fn registered(secret: Option<&str>) -> OidcClient {
    OidcClient {
        client_id: "ostrel-ui".to_owned(),
        client_secret: secret.map(str::to_owned),
        redirect_uri: REDIRECT.to_owned(),
    }
}

async fn issuer() -> FakeOidcIssuer {
    let issuer = FakeOidcIssuer::start(registered(Some("shh")), now()).await;
    issuer.sign_in_as(&json!({"sub": "ann", "email": "ann@acme.com", "groups": ["ops"]}));
    issuer
}

fn browser() -> Client {
    Client::builder().redirect(Policy::none()).build().unwrap()
}

fn challenge() -> String {
    URL_SAFE_NO_PAD.encode(digest(&SHA256, VERIFIER.as_bytes()))
}

fn authorize_url(issuer: &FakeOidcIssuer, extra: &[(&str, &str)]) -> String {
    let mut query = vec![
        ("response_type", "code"),
        ("client_id", "ostrel-ui"),
        ("redirect_uri", REDIRECT),
        ("scope", "openid email"),
        ("state", "st-1"),
        ("nonce", "no-1"),
        ("code_challenge_method", "S256"),
    ];
    let challenge = challenge();
    query.push(("code_challenge", &challenge));
    query.retain(|(name, _)| !extra.iter().any(|(other, _)| other == name));
    query.extend(extra.iter().copied().filter(|(_, value)| !value.is_empty()));
    let text: Vec<String> = query
        .iter()
        .map(|(name, value)| format!("{name}={}", percent_encode(value)))
        .collect();
    format!("{}/authorize?{}", issuer.issuer(), text.join("&"))
}

fn location(response: &Response) -> String {
    response
        .headers()
        .get("location")
        .expect("the response redirects")
        .to_str()
        .unwrap()
        .to_owned()
}

fn code_of(location: &str) -> String {
    let query = location.split_once('?').unwrap().1;
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix("code="))
        .expect("the redirect carries a code")
        .to_owned()
}

async fn signed_in_code(issuer: &FakeOidcIssuer) -> String {
    let response = browser()
        .get(authorize_url(issuer, &[]))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FOUND);
    code_of(&location(&response))
}

async fn exchange(
    issuer: &FakeOidcIssuer,
    form: &[(&str, &str)],
    secret: Option<&str>,
) -> Response {
    let mut request = Client::new().post(format!("{}/token", issuer.issuer()));
    if let Some(secret) = secret {
        request = request.basic_auth("ostrel-ui", Some(secret));
    }
    request.form(form).send().await.unwrap()
}

fn exchange_form<'a>(
    code: &'a str,
    verifier: &'a str,
    redirect: &'a str,
) -> Vec<(&'a str, &'a str)> {
    vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect),
        ("code_verifier", verifier),
    ]
}

fn claims_of(token: &str) -> Value {
    let payload = token.split('.').nth(1).unwrap();
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap()
}

async fn id_token(issuer: &FakeOidcIssuer) -> String {
    let code = signed_in_code(issuer).await;
    let response = exchange(
        issuer,
        &exchange_form(&code, VERIFIER, REDIRECT),
        Some("shh"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let answer: Value = response.json().await.unwrap();
    answer["id_token"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn the_discovery_document_names_the_endpoints_of_the_issuer() {
    let issuer = issuer().await;

    let document: Value = Client::new()
        .get(format!(
            "{}/.well-known/openid-configuration",
            issuer.issuer()
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let base = issuer.issuer();
    assert_eq!(
        document,
        json!({
            "issuer": base,
            "authorization_endpoint": format!("{base}/authorize"),
            "token_endpoint": format!("{base}/token"),
            "revocation_endpoint": format!("{base}/revoke"),
            "jwks_uri": format!("{base}/jwks.json"),
            "response_types_supported": ["code"],
            "id_token_signing_alg_values_supported": ["EdDSA"],
            "code_challenge_methods_supported": ["S256"],
        })
    );
}

#[tokio::test]
async fn the_key_set_holds_one_ed25519_key() {
    let issuer = issuer().await;

    let keys: Value = Client::new()
        .get(format!("{}/jwks.json", issuer.issuer()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let keys = keys["keys"].as_array().unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0]["kty"], "OKP");
    assert_eq!(keys[0]["crv"], "Ed25519");
    assert_eq!(keys[0]["kid"], "fake-oidc-1");
}

#[tokio::test]
async fn the_authorization_endpoint_signs_in_the_configured_user_and_sends_the_code_and_state_back()
{
    let issuer = issuer().await;

    let response = browser()
        .get(authorize_url(&issuer, &[]))
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::FOUND);
    let target = location(&response);
    assert!(target.starts_with(&format!("{REDIRECT}?code=")), "{target}");
    assert!(target.ends_with("&state=st-1"), "{target}");
}

#[tokio::test]
async fn an_unregistered_redirect_uri_is_refused_without_a_redirect() {
    let issuer = issuer().await;

    let response = browser()
        .get(authorize_url(
            &issuer,
            &[("redirect_uri", "https://evil.example/cb")],
        ))
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(response.headers().get("location").is_none());
}

#[tokio::test]
async fn an_unknown_client_is_refused_without_a_redirect() {
    let issuer = issuer().await;

    let response = browser()
        .get(authorize_url(&issuer, &[("client_id", "someone-else")]))
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(response.headers().get("location").is_none());
}

#[tokio::test]
async fn a_request_without_a_challenge_or_with_a_plain_one_is_sent_back_as_invalid() {
    let issuer = issuer().await;
    for extra in [
        vec![("code_challenge", "")],
        vec![("code_challenge_method", "plain")],
        vec![("state", "")],
        vec![("response_type", "token")],
    ] {
        let response = browser()
            .get(authorize_url(&issuer, &extra))
            .send()
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::FOUND, "{extra:?}");
        let target = location(&response);
        assert!(
            target.starts_with(&format!("{REDIRECT}?error=invalid_request")),
            "{extra:?}: {target}"
        );
    }
}

#[tokio::test]
async fn with_nobody_to_sign_in_the_issuer_answers_access_denied() {
    let issuer = FakeOidcIssuer::start(registered(None), now()).await;

    let response = browser()
        .get(authorize_url(&issuer, &[]))
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(
        location(&response),
        format!("{REDIRECT}?error=access_denied&state=st-1")
    );
}

#[tokio::test]
async fn the_code_gives_an_id_token_signed_with_the_key_of_the_issuer() {
    let issuer = issuer().await;

    let token = id_token(&issuer).await;

    let parts: Vec<&str> = token.split('.').collect();
    assert_eq!(parts.len(), 3);
    let header: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
    assert_eq!(
        header,
        json!({"alg": "EdDSA", "kid": "fake-oidc-1", "typ": "JWT"})
    );
    let keys: Value = Client::new()
        .get(format!("{}/jwks.json", issuer.issuer()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let public = URL_SAFE_NO_PAD
        .decode(keys["keys"][0]["x"].as_str().unwrap())
        .unwrap();
    let signature = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
    assert!(
        UnparsedPublicKey::new(&ED25519, public)
            .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature)
            .is_ok()
    );
}

#[tokio::test]
async fn the_id_token_carries_the_claims_of_the_user_the_audience_the_nonce_and_the_times_of_the_issuer()
 {
    let issuer = issuer().await;

    let claims = claims_of(&id_token(&issuer).await);

    assert_eq!(
        claims,
        json!({
            "iss": issuer.issuer(),
            "aud": "ostrel-ui",
            "sub": "ann",
            "email": "ann@acme.com",
            "groups": ["ops"],
            "nonce": "no-1",
            "iat": NOW,
            "exp": NOW + 300,
        })
    );
}

#[tokio::test]
async fn a_code_is_good_once() {
    let issuer = issuer().await;
    let code = signed_in_code(&issuer).await;
    let form = exchange_form(&code, VERIFIER, REDIRECT);

    let first = exchange(&issuer, &form, Some("shh")).await;
    let second = exchange(&issuer, &form, Some("shh")).await;

    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(second.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        second.json::<Value>().await.unwrap(),
        json!({"error": "invalid_grant"})
    );
}

#[tokio::test]
async fn a_verifier_that_is_not_the_one_of_the_challenge_is_refused_and_spends_the_code() {
    let issuer = issuer().await;
    let code = signed_in_code(&issuer).await;

    let wrong = exchange(
        &issuer,
        &exchange_form(&code, "another-verifier", REDIRECT),
        Some("shh"),
    )
    .await;
    let right = exchange(
        &issuer,
        &exchange_form(&code, VERIFIER, REDIRECT),
        Some("shh"),
    )
    .await;

    assert_eq!(wrong.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        wrong.json::<Value>().await.unwrap(),
        json!({"error": "invalid_grant"})
    );
    assert_eq!(right.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_redirect_uri_that_is_not_the_one_of_the_request_is_refused() {
    let issuer = issuer().await;
    let code = signed_in_code(&issuer).await;

    let response = exchange(
        &issuer,
        &exchange_form(&code, VERIFIER, "https://ostrel.acme.com/elsewhere"),
        Some("shh"),
    )
    .await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"error": "invalid_grant"})
    );
}

#[tokio::test]
async fn a_code_nobody_was_given_is_refused() {
    let issuer = issuer().await;

    let response = exchange(
        &issuer,
        &exchange_form("not-a-code", VERIFIER, REDIRECT),
        Some("shh"),
    )
    .await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_confidential_client_that_gives_no_secret_or_another_is_refused() {
    let issuer = issuer().await;
    let code = signed_in_code(&issuer).await;
    let form = exchange_form(&code, VERIFIER, REDIRECT);

    let none = exchange(&issuer, &form, None).await;
    let wrong = exchange(&issuer, &form, Some("nope")).await;
    let right = exchange(&issuer, &form, Some("shh")).await;

    assert_eq!(none.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        none.json::<Value>().await.unwrap(),
        json!({"error": "invalid_client"})
    );
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(right.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_public_client_names_itself_in_the_body() {
    let issuer = FakeOidcIssuer::start(registered(None), now()).await;
    issuer.sign_in_as(&json!({"sub": "ann"}));
    let code = signed_in_code(&issuer).await;
    let mut form = exchange_form(&code, VERIFIER, REDIRECT);
    form.push(("client_id", "ostrel-ui"));

    let response = exchange(&issuer, &form, None).await;

    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn an_id_token_can_be_made_for_another_audience() {
    let issuer = issuer().await;
    issuer.issue_for_audience("someone-else");

    let claims = claims_of(&id_token(&issuer).await);

    assert_eq!(claims["aud"], "someone-else");
}

#[tokio::test]
async fn an_id_token_can_carry_another_nonce_or_none() {
    let issuer = issuer().await;
    issuer.issue_nonce(Some("forged"));
    assert_eq!(claims_of(&id_token(&issuer).await)["nonce"], "forged");

    issuer.issue_nonce(None);
    assert!(claims_of(&id_token(&issuer).await).get("nonce").is_none());
}

#[tokio::test]
async fn an_id_token_is_dated_by_the_clock_the_test_sets() {
    let issuer = issuer().await;
    issuer.set_now(now() + Duration::from_hours(1));

    let claims = claims_of(&id_token(&issuer).await);

    assert_eq!(claims["iat"], NOW + 3600);
    assert_eq!(claims["exp"], NOW + 3600 + 300);
}

#[tokio::test]
async fn the_next_token_request_can_be_refused_and_the_one_after_is_served() {
    let issuer = issuer().await;
    issuer.refuse_next_token_request("temporarily_unavailable");
    let code = signed_in_code(&issuer).await;
    let form = exchange_form(&code, VERIFIER, REDIRECT);

    let refused = exchange(&issuer, &form, Some("shh")).await;
    let served = exchange(&issuer, &form, Some("shh")).await;

    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        refused.json::<Value>().await.unwrap(),
        json!({"error": "temporarily_unavailable"})
    );
    assert_eq!(served.status(), StatusCode::OK);
}

#[tokio::test]
async fn the_requests_the_issuer_served_are_recorded() {
    let issuer = issuer().await;
    let code = signed_in_code(&issuer).await;
    exchange(
        &issuer,
        &exchange_form(&code, VERIFIER, REDIRECT),
        Some("shh"),
    )
    .await;

    let authorizations = issuer.authorization_requests();
    let tokens = issuer.token_requests();

    assert_eq!(authorizations.len(), 1);
    assert_eq!(authorizations[0].query["state"], "st-1");
    assert_eq!(authorizations[0].query["nonce"], "no-1");
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].form["code"], code);
    assert_eq!(tokens[0].form["code_verifier"], VERIFIER);
}

#[tokio::test]
async fn a_browser_less_sign_in_gives_what_the_browser_would_be_redirected_to() {
    let issuer = issuer().await;
    let url = authorize_url(&issuer, &[]);

    let target = issuer.sign_in(&url);

    assert!(target.starts_with(&format!("{REDIRECT}?code=")), "{target}");
    assert!(target.ends_with("&state=st-1"), "{target}");
    assert_eq!(issuer.authorization_requests().len(), 1);
    let code = code_of(&target);
    let response = exchange(
        &issuer,
        &exchange_form(&code, VERIFIER, REDIRECT),
        Some("shh"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_browser_less_sign_in_of_an_unregistered_address_says_what_the_browser_would_see() {
    let issuer = issuer().await;
    let url = authorize_url(&issuer, &[("redirect_uri", "https://evil.example/cb")]);

    assert_eq!(issuer.sign_in(&url), "");
}

#[test]
fn the_query_of_a_url_is_decoded_and_stops_at_a_fragment() {
    assert_eq!(
        query_of("https://x.example/cb?a=1&b=two%20words&c=a%2Bb+c&d=#frag"),
        BTreeMap::from([
            ("a".to_owned(), "1".to_owned()),
            ("b".to_owned(), "two words".to_owned()),
            ("c".to_owned(), "a+b c".to_owned()),
            ("d".to_owned(), String::new()),
        ])
    );
    assert_eq!(query_of("https://x.example/cb"), BTreeMap::new());
}

const LOOPBACK: &str = "http://127.0.0.1/callback";

async fn cli_issuer() -> FakeOidcIssuer {
    let issuer = FakeOidcIssuer::start(
        OidcClient {
            client_id: "ostrel-cli".to_owned(),
            client_secret: None,
            redirect_uri: LOOPBACK.to_owned(),
        },
        now(),
    )
    .await;
    issuer.sign_in_as(&json!({"sub": "ann"}));
    issuer
}

fn cli_authorize_url(issuer: &FakeOidcIssuer, redirect: &str) -> String {
    format!(
        "{}/authorize?response_type=code&client_id=ostrel-cli&redirect_uri={}&scope=openid&state=st-1&code_challenge={}&code_challenge_method=S256",
        issuer.issuer(),
        percent_encode(redirect),
        challenge()
    )
}

#[tokio::test]
async fn a_client_registered_on_a_loopback_address_is_sent_back_to_whatever_port_the_cli_listens_on()
 {
    let issuer = cli_issuer().await;

    let response = browser()
        .get(cli_authorize_url(
            &issuer,
            "http://127.0.0.1:43211/callback",
        ))
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::FOUND);
    assert!(
        location(&response).starts_with("http://127.0.0.1:43211/callback?code="),
        "{}",
        location(&response)
    );
}

#[tokio::test]
async fn a_loopback_registration_does_not_admit_another_host_path_or_a_port_that_is_not_one() {
    let issuer = cli_issuer().await;

    for redirect in [
        "http://127.0.0.1.evil.example:43211/callback",
        "http://127.0.0.1:43211/other",
        "http://127.0.0.1:port/callback",
        "http://localhost:43211/callback",
        "https://127.0.0.1:43211/callback",
    ] {
        let response = browser()
            .get(cli_authorize_url(&issuer, redirect))
            .send()
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{redirect}");
    }
}

#[tokio::test]
async fn the_code_of_a_loopback_login_is_exchanged_by_a_public_client_for_tokens_with_a_refresh_token()
 {
    let issuer = cli_issuer().await;
    let redirect = "http://127.0.0.1:43211/callback";
    let response = browser()
        .get(cli_authorize_url(&issuer, redirect))
        .send()
        .await
        .unwrap();
    let code = code_of(&location(&response));

    let exchanged = Client::new()
        .post(format!("{}/token", issuer.issuer()))
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", redirect),
            ("code_verifier", VERIFIER),
            ("client_id", "ostrel-cli"),
        ])
        .send()
        .await
        .unwrap();

    assert_eq!(exchanged.status(), StatusCode::OK);
    let answer: Value = exchanged.json().await.unwrap();
    assert_eq!(answer["access_token"], "fake-access-token");
    assert_eq!(answer["refresh_token"], "fake-refresh-token");
}

#[tokio::test]
async fn the_revocation_endpoint_records_what_it_was_asked_and_answers_200() {
    let issuer = cli_issuer().await;

    let revoked = Client::new()
        .post(format!("{}/revoke", issuer.issuer()))
        .form(&[
            ("token", "fake-refresh-token"),
            ("token_type_hint", "refresh_token"),
            ("client_id", "ostrel-cli"),
        ])
        .send()
        .await
        .unwrap();

    assert_eq!(revoked.status(), StatusCode::OK);
    let asked = issuer.revocation_requests();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].form["token"], "fake-refresh-token");
    assert_eq!(asked[0].form["token_type_hint"], "refresh_token");
}

#[tokio::test]
async fn a_revocation_by_a_client_that_is_not_the_registered_one_is_refused() {
    let issuer = cli_issuer().await;

    let revoked = Client::new()
        .post(format!("{}/revoke", issuer.issuer()))
        .form(&[("token", "t"), ("client_id", "someone-else")])
        .send()
        .await
        .unwrap();

    assert_eq!(revoked.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_next_revocation_can_be_made_to_fail_with_a_status_and_only_that_one() {
    let issuer = cli_issuer().await;
    issuer.refuse_next_revocation(503);
    let ask = || async {
        Client::new()
            .post(format!("{}/revoke", issuer.issuer()))
            .form(&[("token", "t"), ("client_id", "ostrel-cli")])
            .send()
            .await
            .unwrap()
            .status()
    };

    assert_eq!(ask().await, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(ask().await, StatusCode::OK);
}
