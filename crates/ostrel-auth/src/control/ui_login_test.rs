use std::collections::BTreeMap;
use std::time::Duration;

use reqwest::Url;
use serde_json::{Value, json};

use super::*;
use crate::test_support::at;

const NOW: u64 = 1_800_000_000;
const WINDOW: Duration = Duration::from_mins(10);
const ISSUER: &str = "https://login.acme.com";

fn settings() -> UiLoginSettings {
    UiLoginSettings {
        issuer_name: "corp".to_owned(),
        client_id: "ostrel-ui".to_owned(),
        client_secret: Some("shh".to_owned()),
        scopes: vec!["openid".to_owned(), "email".to_owned()],
        redirect_url: "https://ostrel.acme.com/ui/auth/callback".to_owned(),
    }
}

fn endpoints() -> Endpoints {
    Endpoints {
        authorization: "https://login.acme.com/authorize".to_owned(),
        token: "https://login.acme.com/token".to_owned(),
    }
}

fn begun(return_to: &str) -> Begun {
    begin(&settings(), &endpoints(), return_to, at(NOW), WINDOW).unwrap()
}

fn query(url: &str) -> BTreeMap<String, String> {
    Url::parse(url)
        .unwrap()
        .query_pairs()
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect()
}

fn pending() -> PendingLogin {
    PendingLogin {
        state: "the-state".to_owned(),
        nonce: "the-nonce".to_owned(),
        verifier: "the-verifier".to_owned(),
        return_to: "/ui/".to_owned(),
        expires: at(NOW + 600),
    }
}

fn callback(code: Option<&str>, state: Option<&str>) -> CallbackQuery {
    CallbackQuery {
        code: code.map(str::to_owned),
        state: state.map(str::to_owned),
        error: None,
        error_description: None,
    }
}

#[test]
fn the_challenge_is_the_s256_of_the_verifier() {
    assert_eq!(
        code_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
}

#[test]
fn the_authorization_url_asks_for_a_code_with_every_parameter_of_the_flow() {
    let begun = begun("/ui/calls");

    let url = Url::parse(&begun.url).unwrap();
    let query = query(&begun.url);

    assert_eq!(url.origin().ascii_serialization(), "https://login.acme.com");
    assert_eq!(url.path(), "/authorize");
    assert_eq!(query["response_type"], "code");
    assert_eq!(query["client_id"], "ostrel-ui");
    assert_eq!(
        query["redirect_uri"],
        "https://ostrel.acme.com/ui/auth/callback"
    );
    assert_eq!(query["scope"], "openid email");
    assert_eq!(query["state"], begun.pending.state);
    assert_eq!(query["nonce"], begun.pending.nonce);
    assert_eq!(query["code_challenge_method"], "S256");
    assert_eq!(
        query["code_challenge"],
        code_challenge(&begun.pending.verifier)
    );
    assert_eq!(query.len(), 8, "{query:?}");
}

#[test]
fn the_authorization_url_keeps_what_the_endpoint_already_asks() {
    let mut endpoints = endpoints();
    endpoints.authorization = "https://login.acme.com/authorize?tenant=acme".to_owned();

    let begun = begin(&settings(), &endpoints, "/ui/", at(NOW), WINDOW).unwrap();

    assert_eq!(query(&begun.url)["tenant"], "acme");
    assert_eq!(query(&begun.url)["state"], begun.pending.state);
}

#[test]
fn the_authorization_url_never_carries_the_secret_or_the_verifier() {
    let begun = begun("/ui/");

    assert!(!begun.url.contains("shh"), "{}", begun.url);
    assert!(
        !begun.url.contains(&begun.pending.verifier),
        "{}",
        begun.url
    );
}

#[test]
fn a_pending_login_holds_what_the_callback_will_check_and_ends_after_the_window() {
    let begun = begun("/ui/calls?state=RUNNING");

    assert_eq!(begun.pending.return_to, "/ui/calls?state=RUNNING");
    assert_eq!(begun.pending.expires, at(NOW) + WINDOW);
    for secret in [
        &begun.pending.state,
        &begun.pending.nonce,
        &begun.pending.verifier,
    ] {
        assert_eq!(secret.len(), 43, "{secret}");
    }
    assert_ne!(begun.pending.state, begun.pending.nonce);
    assert_ne!(begun.pending.state, begun.pending.verifier);
    assert_ne!(begun.pending.nonce, begun.pending.verifier);
}

#[test]
fn two_logins_begun_together_share_no_state_nonce_or_verifier() {
    let (first, second) = (begun("/ui/"), begun("/ui/"));

    assert_ne!(first.pending.state, second.pending.state);
    assert_ne!(first.pending.nonce, second.pending.nonce);
    assert_ne!(first.pending.verifier, second.pending.verifier);
}

#[test]
fn a_login_asked_to_return_outside_the_ui_returns_to_the_ui() {
    assert_eq!(begun("https://evil.example/ui/").pending.return_to, "/ui/");
    assert_eq!(begun("/api/v1/me").pending.return_to, "/ui/");
}

#[test]
fn only_a_path_of_the_ui_is_a_place_to_return_to() {
    let accepted = [
        "/ui/",
        "/ui/calls",
        "/ui/calls?state=RUNNING&op=a.b%2Fc",
        "/ui/contracts/acme.orders/revisions/3",
        "/ui/auth/login",
    ];
    for path in accepted {
        assert_eq!(return_path(Some(path)), path, "{path}");
    }
    let refused = [
        "",
        "/",
        "/ui",
        "/uix/",
        "ui/calls",
        "//evil.example/ui/",
        "https://evil.example/ui/",
        "http://localhost/ui/",
        "javascript:alert(1)",
        "/\\evil.example",
        "/ui/\\evil.example",
        "/api/v1/me",
        "/ui/../api/v1/me",
        "/ui/calls/../../api",
        "/ui/calls\r\nSet-Cookie: a=b",
        "/ui/calls x",
        "/ui/calls\t",
        "/ui/\u{e9}",
    ];
    for path in refused {
        assert_eq!(return_path(Some(path)), "/ui/", "{path:?}");
    }
    assert_eq!(return_path(None), "/ui/");
}

#[test]
fn a_return_path_of_512_bytes_is_kept_and_one_more_is_not() {
    let at_the_limit = format!("/ui/{}", "a".repeat(508));
    let over = format!("/ui/{}", "a".repeat(509));

    assert_eq!(return_path(Some(&at_the_limit)), at_the_limit);
    assert_eq!(return_path(Some(&over)), "/ui/");
}

#[test]
fn a_callback_with_the_state_and_a_code_gives_the_code() {
    assert_eq!(
        accept_callback(&pending(), &callback(Some("c0de"), Some("the-state"))),
        Ok("c0de".to_owned())
    );
}

#[test]
fn a_callback_with_another_state_is_refused_whatever_else_it_carries() {
    assert_eq!(
        accept_callback(&pending(), &callback(Some("c0de"), Some("other"))),
        Err(CallbackRefused::StateMismatch)
    );
    let mut refusal = callback(None, Some("other"));
    refusal.error = Some("access_denied".to_owned());
    assert_eq!(
        accept_callback(&pending(), &refusal),
        Err(CallbackRefused::StateMismatch)
    );
}

#[test]
fn a_callback_with_no_state_is_a_state_mismatch() {
    assert_eq!(
        accept_callback(&pending(), &callback(Some("c0de"), None)),
        Err(CallbackRefused::StateMismatch)
    );
    assert_eq!(
        accept_callback(&pending(), &callback(Some("c0de"), Some(""))),
        Err(CallbackRefused::StateMismatch)
    );
}

#[test]
fn a_state_that_differs_only_in_length_is_a_mismatch() {
    assert_eq!(
        accept_callback(&pending(), &callback(Some("c0de"), Some("the-stat"))),
        Err(CallbackRefused::StateMismatch)
    );
    assert_eq!(
        accept_callback(&pending(), &callback(Some("c0de"), Some("the-state2"))),
        Err(CallbackRefused::StateMismatch)
    );
}

#[test]
fn an_error_of_the_issuer_with_the_right_state_is_the_issuers_refusal() {
    let mut refusal = callback(None, Some("the-state"));
    refusal.error = Some("access_denied".to_owned());
    refusal.error_description = Some("the user said no".to_owned());

    assert_eq!(
        accept_callback(&pending(), &refusal),
        Err(CallbackRefused::IssuerRefused {
            error: "access_denied".to_owned(),
            description: Some("the user said no".to_owned()),
        })
    );
}

#[test]
fn an_error_of_the_issuer_wins_over_a_code_that_came_with_it() {
    let mut refusal = callback(Some("c0de"), Some("the-state"));
    refusal.error = Some("server_error".to_owned());

    assert_eq!(
        accept_callback(&pending(), &refusal),
        Err(CallbackRefused::IssuerRefused {
            error: "server_error".to_owned(),
            description: None,
        })
    );
}

#[test]
fn a_callback_without_a_code_is_refused_for_it() {
    assert_eq!(
        accept_callback(&pending(), &callback(None, Some("the-state"))),
        Err(CallbackRefused::MissingCode)
    );
    assert_eq!(
        accept_callback(&pending(), &callback(Some(""), Some("the-state"))),
        Err(CallbackRefused::MissingCode)
    );
}

#[test]
fn an_id_token_with_the_nonce_of_the_login_matches() {
    assert_eq!(check_nonce(&pending(), Some("the-nonce")), Ok(()));
}

#[test]
fn an_id_token_with_another_or_no_nonce_does_not() {
    assert_eq!(
        check_nonce(&pending(), Some("other")),
        Err(CallbackRefused::NonceMismatch)
    );
    assert_eq!(
        check_nonce(&pending(), Some("")),
        Err(CallbackRefused::NonceMismatch)
    );
    assert_eq!(
        check_nonce(&pending(), None),
        Err(CallbackRefused::NonceMismatch)
    );
    assert_eq!(
        check_nonce(&pending(), Some("the-nonc")),
        Err(CallbackRefused::NonceMismatch)
    );
}

fn document() -> Value {
    json!({
        "issuer": ISSUER,
        "authorization_endpoint": "https://login.acme.com/authorize",
        "token_endpoint": "https://login.acme.com/token",
    })
}

#[test]
fn a_discovery_document_of_the_issuer_gives_its_two_endpoints() {
    assert_eq!(
        Endpoints::from_discovery(ISSUER, &document()),
        Ok(endpoints())
    );
}

#[test]
fn a_discovery_document_of_another_issuer_is_refused() {
    let mut other = document();
    other["issuer"] = json!("https://login.evil.example");

    assert_eq!(
        Endpoints::from_discovery(ISSUER, &other),
        Err(DiscoveryError::IssuerMismatch {
            found: "https://login.evil.example".to_owned()
        })
    );
    let mut slash = document();
    slash["issuer"] = json!("https://login.acme.com/");
    assert_eq!(
        Endpoints::from_discovery(ISSUER, &slash),
        Err(DiscoveryError::IssuerMismatch {
            found: "https://login.acme.com/".to_owned()
        })
    );
}

#[test]
fn a_discovery_document_without_an_issuer_or_an_endpoint_is_refused_naming_it() {
    for missing in ["issuer", "authorization_endpoint", "token_endpoint"] {
        let mut incomplete = document();
        incomplete.as_object_mut().unwrap().remove(missing);

        assert_eq!(
            Endpoints::from_discovery(ISSUER, &incomplete),
            Err(DiscoveryError::Missing { name: missing }),
            "{missing}"
        );
    }
    let mut wrong_type = document();
    wrong_type["token_endpoint"] = json!(7);
    assert_eq!(
        Endpoints::from_discovery(ISSUER, &wrong_type),
        Err(DiscoveryError::Missing {
            name: "token_endpoint"
        })
    );
}

#[test]
fn an_endpoint_that_is_neither_https_nor_this_machine_is_refused() {
    for url in [
        "http://login.acme.com/authorize",
        "ftp://login.acme.com/authorize",
        "login.acme.com/authorize",
        "http://127.0.0.1.evil.example/authorize",
    ] {
        let mut insecure = document();
        insecure["authorization_endpoint"] = json!(url);

        assert_eq!(
            Endpoints::from_discovery(ISSUER, &insecure),
            Err(DiscoveryError::NotSecure {
                name: "authorization_endpoint",
                url: url.to_owned()
            }),
            "{url}"
        );
    }
    let mut insecure_token = document();
    insecure_token["token_endpoint"] = json!("http://login.acme.com/token");
    assert_eq!(
        Endpoints::from_discovery(ISSUER, &insecure_token),
        Err(DiscoveryError::NotSecure {
            name: "token_endpoint",
            url: "http://login.acme.com/token".to_owned()
        })
    );
}

#[test]
fn an_endpoint_on_this_machine_may_be_plain_http() {
    for host in ["127.0.0.1:9000", "localhost:9000", "[::1]:9000"] {
        let issuer = format!("http://{host}");
        let local = json!({
            "issuer": issuer,
            "authorization_endpoint": format!("http://{host}/authorize"),
            "token_endpoint": format!("http://{host}/token"),
        });

        assert_eq!(
            Endpoints::from_discovery(&issuer, &local),
            Ok(Endpoints {
                authorization: format!("http://{host}/authorize"),
                token: format!("http://{host}/token"),
            }),
            "{host}"
        );
    }
}

#[test]
fn an_issuer_that_is_not_secure_is_refused_before_it_is_asked() {
    assert_eq!(
        require_secure("issuer", "http://login.acme.com"),
        Err(DiscoveryError::NotSecure {
            name: "issuer",
            url: "http://login.acme.com".to_owned()
        })
    );
    assert_eq!(require_secure("issuer", "https://login.acme.com"), Ok(()));
}

#[test]
fn the_secrets_of_a_login_are_not_in_what_its_types_print() {
    let begun = begun("/ui/");
    let shown = [
        format!("{:?}", settings()),
        format!("{begun:?}"),
        format!("{:?}", begun.pending),
    ]
    .join("\n");

    for secret in [
        "shh",
        begun.pending.state.as_str(),
        begun.pending.nonce.as_str(),
        begun.pending.verifier.as_str(),
    ] {
        assert!(!shown.contains(secret), "{secret} in {shown}");
    }
    assert!(shown.contains("ostrel-ui"), "{shown}");
}
