use super::*;

use std::time::Duration;

use serde_json::json;

use crate::test_support::refusing;
use crate::test_support::scripted_control::{Answer, ScriptedControl};

const BOUND: Duration = Duration::from_secs(10);

fn token(text: &str) -> Token {
    Token::new(text.to_owned())
}

async fn sent(
    client: &ControlClient,
    method: Method,
    path: &str,
    query: &[(&str, &str)],
    body: Option<&Value>,
) -> Result<Reply, ClientError> {
    tokio::time::timeout(BOUND, client.send(method, path, query, body))
        .await
        .expect("the control port answers within the bound")
}

#[tokio::test]
async fn a_get_carries_the_path_the_query_in_order_and_the_bearer_token() {
    let control = ScriptedControl::start(vec![Answer::json(200, "{\"items\":[]}")]).await;
    let client = ControlClient::new(&control.url, token("t0k")).expect("a client");

    let reply = sent(
        &client,
        Method::Get,
        "/api/v1/calls",
        &[("op", "a/b"), ("state", "RUNNING")],
        None,
    )
    .await
    .expect("an answer");

    assert_eq!(
        reply,
        Reply {
            status: 200,
            body: json!({"items": []})
        }
    );
    let seen = control.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].method, "GET");
    assert_eq!(seen[0].path, "/api/v1/calls");
    assert_eq!(seen[0].query.as_deref(), Some("op=a%2Fb&state=RUNNING"));
    assert_eq!(seen[0].authorization.as_deref(), Some("Bearer t0k"));
    assert_eq!(seen[0].body, "");
}

#[tokio::test]
async fn a_post_carries_its_body_as_json() {
    let control = ScriptedControl::start(vec![Answer::json(200, "{}")]).await;
    let client = ControlClient::new(&control.url, token("t")).expect("a client");

    sent(
        &client,
        Method::Post,
        "/api/v1/calls:cancel",
        &[],
        Some(&json!({"reason": "r"})),
    )
    .await
    .expect("an answer");

    let seen = control.seen();
    assert_eq!(seen[0].method, "POST");
    assert_eq!(seen[0].path, "/api/v1/calls:cancel");
    assert_eq!(seen[0].query, None);
    assert_eq!(seen[0].content_type.as_deref(), Some("application/json"));
    assert_eq!(seen[0].body, "{\"reason\":\"r\"}");
}

#[tokio::test]
async fn a_delete_is_sent_as_a_delete() {
    let control = ScriptedControl::start(vec![Answer::json(200, "{}")]).await;
    let client = ControlClient::new(&control.url, token("t")).expect("a client");

    sent(&client, Method::Delete, "/api/v1/contracts/a.b", &[], None)
        .await
        .expect("an answer");

    let seen = control.seen();
    assert_eq!(
        (seen[0].method.as_str(), seen[0].path.as_str()),
        ("DELETE", "/api/v1/contracts/a.b")
    );
}

#[tokio::test]
async fn a_problem_is_an_answer_with_its_status_and_not_an_error() {
    let control =
        ScriptedControl::start(vec![Answer::problem(404, "{\"title\":\"Not Found\"}")]).await;
    let client = ControlClient::new(&control.url, token("t")).expect("a client");

    let reply = sent(&client, Method::Get, "/api/v1/ops/x", &[], None)
        .await
        .expect("an answer");

    assert_eq!(
        reply,
        Reply {
            status: 404,
            body: json!({"title": "Not Found"})
        }
    );
}

#[tokio::test]
async fn a_trailing_slash_of_the_server_is_not_doubled() {
    let control = ScriptedControl::start(vec![Answer::json(200, "{}")]).await;
    let client = ControlClient::new(&format!("{}/", control.url), token("t")).expect("a client");

    sent(&client, Method::Get, "/api/v1/me", &[], None)
        .await
        .expect("an answer");

    assert_eq!(control.seen()[0].path, "/api/v1/me");
}

#[tokio::test]
async fn an_answer_that_is_not_json_is_refused_with_its_status_and_text() {
    let control = ScriptedControl::start(vec![Answer {
        status: 502,
        content_type: "text/plain",
        body: "bad gateway".to_owned(),
        location: None,
    }])
    .await;
    let client = ControlClient::new(&control.url, token("t")).expect("a client");

    let refused = sent(&client, Method::Get, "/api/v1/me", &[], None)
        .await
        .expect_err("not json");

    assert_eq!(
        refused.to_string(),
        "the control plane answered 502 without JSON: bad gateway"
    );
}

#[tokio::test]
async fn a_control_port_that_is_not_there_is_named_by_the_url_asked_and_never_the_token() {
    let (_held, address) = refusing();
    let server = format!("http://{address}");
    let client = ControlClient::new(&server, token("never-printed")).expect("a client");

    let refused = sent(&client, Method::Get, "/api/v1/me", &[], None)
        .await
        .expect_err("nothing listens");

    assert_eq!(
        refused.to_string(),
        format!("the control plane at `{server}/api/v1/me` cannot be reached")
    );
    assert!(!format!("{refused:?}").contains("never-printed"));
}

#[test]
fn a_server_that_is_not_an_http_url_is_refused_by_name() {
    for server in ["ftp://host", "host:7790", "", "//host"] {
        let refused = ControlClient::new(server, token("t")).expect_err("not an http url");

        assert_eq!(
            refused.to_string(),
            format!("the server `{server}` is not an http or https URL"),
            "{server}"
        );
    }
}

#[test]
fn an_https_server_is_accepted() {
    assert!(ControlClient::new("https://ostrel.example:7790", token("t")).is_ok());
}

#[test]
fn a_client_never_prints_its_token() {
    let client = ControlClient::new("https://h", token("super-secret")).expect("a client");

    assert!(!format!("{client:?}").contains("super-secret"));
}

#[tokio::test]
async fn the_text_of_an_answer_that_is_not_json_reaches_the_error_escaped_and_bounded() {
    let hostile = format!("<html>\u{1b}[2J\u{9b}\n\u{7f}{}", "z".repeat(2_000));
    let control = ScriptedControl::start(vec![Answer {
        status: 502,
        content_type: "text/html",
        body: hostile,
        location: None,
    }])
    .await;
    let client = ControlClient::new(&control.url, token("t")).expect("a client");

    let refused = sent(&client, Method::Get, "/api/v1/me", &[], None)
        .await
        .expect_err("not json");

    assert_eq!(
        refused.to_string(),
        format!(
            "the control plane answered 502 without JSON: <html>\\x1b[2J\\x9b\\x0a\\x7f{}… (cut after {} characters)",
            "z".repeat(terminal::BODY_LIMIT - 13),
            terminal::BODY_LIMIT
        )
    );
}

#[test]
fn a_server_on_plain_http_to_another_machine_is_refused_naming_the_flag() {
    for server in [
        "http://ostrel.prod:7790",
        "http://10.0.0.5",
        "http://localhost.evil.example",
        "http://127.0.0.1.evil.example",
        "http://[::ffff:127.0.0.1]:1",
    ] {
        let refused = ControlClient::new(server, token("t")).expect_err("insecure");

        assert_eq!(
            refused.to_string(),
            format!(
                "the server `{server}` is not https and not on this machine: refusing to send the token over a connection others can read; give --insecure-http to allow it"
            ),
            "{server}"
        );
    }
}

#[test]
fn https_and_this_machine_are_accepted_without_the_flag() {
    for server in [
        "https://ostrel.prod:7790",
        "http://localhost:7790",
        "http://127.0.0.1:1",
        "http://127.0.0.2",
        "http://[::1]:7790",
    ] {
        assert!(ControlClient::new(server, token("t")).is_ok(), "{server}");
    }
}

#[test]
fn the_flag_allows_plain_http_to_another_machine_and_nothing_else() {
    assert!(ControlClient::connect("http://ostrel.prod:7790", token("t"), true).is_ok());
    assert_eq!(
        ControlClient::connect("ftp://ostrel.prod", token("t"), true)
            .expect_err("not http")
            .to_string(),
        "the server `ftp://ostrel.prod` is not an http or https URL"
    );
}

#[tokio::test]
async fn a_redirect_is_an_error_naming_the_host_and_the_token_goes_nowhere_else() {
    let elsewhere = ScriptedControl::start(vec![Answer::json(200, "{}")]).await;
    let control = ScriptedControl::start(vec![Answer::redirect(
        307,
        &format!("{}/api/v1/me", elsewhere.url),
    )])
    .await;
    let client = ControlClient::new(&control.url, token("never-sent-on")).expect("a client");

    let refused = sent(&client, Method::Get, "/api/v1/me", &[], None)
        .await
        .expect_err("a redirect");

    let host = elsewhere.url.trim_start_matches("http://");
    assert_eq!(
        refused.to_string(),
        format!(
            "the control plane answered 307 and redirects to `{host}`: a redirect is not followed, so the token goes nowhere else"
        )
    );
    assert_eq!(control.seen().len(), 1);
    assert_eq!(elsewhere.seen(), Vec::new());
}

#[tokio::test]
async fn an_answer_of_the_size_of_the_limit_is_read_and_one_byte_more_is_refused() {
    let at_limit = format!("{{\"pad\":\"{}\"}}", "x".repeat(ANSWER_LIMIT - 10));
    assert_eq!(at_limit.len(), ANSWER_LIMIT);
    let over = format!("{{\"pad\":\"{}\"}}", "x".repeat(ANSWER_LIMIT - 9));
    let control = ScriptedControl::start(vec![
        Answer::json(200, &at_limit),
        Answer::json(200, &over),
    ])
    .await;
    let client = ControlClient::new(&control.url, token("t0k")).expect("a client");

    let read = sent(&client, Method::Get, "/api/v1/me", &[], None)
        .await
        .expect("an answer at the limit");
    let refused = sent(&client, Method::Get, "/api/v1/me", &[], None)
        .await
        .expect_err("an answer over the limit");

    assert_eq!(read.status, 200);
    assert_eq!(
        refused.to_string(),
        format!(
            "the control plane at `{}/api/v1/me` answered more than 1048576 bytes",
            control.url
        )
    );
}
