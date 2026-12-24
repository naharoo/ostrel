//! The MCP endpoint, spoken to in JSON-RPC over a scripted Admin API: who may list and call what, what is
//! audited, where a request is said to come from, and what an unauthenticated client is told.

use axum::Router;
use axum::http::{Method, StatusCode};
use ostrel_auth::token_issuers::BearerToken;
use ostrel_core::call_listing::{CallFilter, CallState, CallSummary, Page, Paged};
use ostrel_core::cancellation::CancelReason;
use ostrel_gateway_proto::identifiers::CallId;
use serde_json::{Value, json};

use super::challenging_with_resource_metadata;
use super::test_support::{BASE, Reply, Setup, app, rpc, rpc_from, send, tool_names};
use crate::admin_api::calls_test::summary;
use crate::admin_api::test_support::{
    CapturedLog, Commands, Queries, admin_token, forged_token, held_write, operator_token,
    roleless_token, scripted_read, scripted_write, unreachable_reads, unreachable_writes,
    viewer_token,
};
use crate::admin_api::{AdminReads, AdminWrites, CancelAnswer};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";

const VIEWER_TOOLS: [&str; 10] = [
    "list_contracts",
    "get_contract",
    "diff_revisions",
    "check_contract",
    "list_ops",
    "get_op_policy",
    "list_registrations",
    "list_calls",
    "get_call",
    "list_nodes",
];

fn writes_on() -> Setup {
    Setup {
        allow_writes: true,
        ..Setup::default()
    }
}

fn nothing_to_reach() -> Router {
    app(&Setup::default(), unreachable_reads(), unreachable_writes())
}

fn listing() -> (Router, Queries<(CallFilter, Page)>) {
    let (calls, queries) = scripted_read(|| {
        Ok(Paged {
            items: vec![summary(CALL, CallState::Running, None)],
            next: None,
        })
    });
    let reads = AdminReads {
        calls,
        ..unreachable_reads()
    };
    (app(&Setup::default(), reads, unreachable_writes()), queries)
}

fn cancelling(setup: &Setup) -> (Router, Commands<(CallId, String, CancelReason)>) {
    let (cancel, commands) = scripted_write(|| {
        Ok(Some(CancelAnswer {
            call_id: CALL.parse().unwrap(),
            outcome: None,
            made: true,
            trace_id: String::new(),
            span_id: String::new(),
        }))
    });
    (
        app(
            setup,
            unreachable_reads(),
            AdminWrites {
                cancel,
                ..unreachable_writes()
            },
        ),
        commands,
    )
}

async fn call_tool(app: &Router, token: &BearerToken, name: &str, arguments: Value) -> Reply {
    rpc(
        app,
        Some(token),
        "tools/call",
        json!({"name": name, "arguments": arguments}),
    )
    .await
}

fn result_of(reply: &Reply) -> Value {
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    reply.json()["result"].clone()
}

fn text_of(result: &Value) -> String {
    result["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

fn lines(log: &CapturedLog, action: &str) -> Vec<String> {
    log.text()
        .lines()
        .filter(|line| line.contains(&format!(" action={action} ")))
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn a_viewer_is_offered_the_tools_of_the_viewer_role_and_no_other() {
    assert_eq!(
        tool_names(&nothing_to_reach(), &viewer_token()).await,
        VIEWER_TOOLS
    );
}

#[tokio::test]
async fn an_operator_is_also_offered_the_dedup_record_and_an_admin_the_config_and_the_audit() {
    let app = nothing_to_reach();

    let operator = tool_names(&app, &operator_token()).await;
    let admin = tool_names(&app, &admin_token()).await;

    assert_eq!(operator.len(), 11);
    assert!(operator.contains(&"get_dedup_record".to_owned()));
    assert!(!operator.contains(&"get_config".to_owned()));
    assert_eq!(admin.len(), 13);
    assert!(admin.contains(&"get_config".to_owned()) && admin.contains(&"list_audit".to_owned()));
}

#[tokio::test]
async fn no_role_is_offered_a_tool_that_reads_a_payload_or_pushes_a_contract() {
    let app = app(&writes_on(), unreachable_reads(), unreachable_writes());

    let names = tool_names(&app, &admin_token()).await;

    assert!(
        names
            .iter()
            .all(|name| !name.contains("payload") && !name.contains("push")),
        "{names:?}"
    );
    assert_eq!(names.len(), 14);
}

#[tokio::test]
async fn cancel_call_is_absent_from_the_list_with_writes_off_even_for_an_admin() {
    let names = tool_names(&nothing_to_reach(), &admin_token()).await;

    assert!(!names.contains(&"cancel_call".to_owned()), "{names:?}");
}

#[tokio::test]
async fn cancel_call_is_refused_by_name_with_writes_off_and_no_cancel_is_made() {
    let (app, commands) = cancelling(&Setup::default());
    let log = CapturedLog::default();
    let _guard = log.guard();

    let reply = call_tool(
        &app,
        &admin_token(),
        "cancel_call",
        json!({"call_id": CALL, "reason": "x"}),
    )
    .await;

    let result = result_of(&reply);
    assert_eq!(result["isError"], json!(true));
    assert_eq!(
        text_of(&result),
        "`cancel_call` is not available: `control.mcp.allow_writes` is false"
    );
    assert_eq!(commands.received().len(), 0);
    let refused = lines(&log, "mcp.tool_called");
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert!(
        refused[0].contains(" surface=mcp ")
            && refused[0].contains(" target=cancel_call ")
            && refused[0].contains(" outcome=denied "),
        "{}",
        refused[0]
    );
}

#[tokio::test]
async fn cancel_call_is_listed_for_an_operator_and_an_admin_with_writes_on_and_not_for_a_viewer() {
    let app = app(&writes_on(), unreachable_reads(), unreachable_writes());

    assert!(
        tool_names(&app, &operator_token())
            .await
            .contains(&"cancel_call".to_owned())
    );
    assert!(
        tool_names(&app, &admin_token())
            .await
            .contains(&"cancel_call".to_owned())
    );
    assert!(
        !tool_names(&app, &viewer_token())
            .await
            .contains(&"cancel_call".to_owned())
    );
}

#[tokio::test]
async fn cancel_call_is_refused_to_a_viewer_with_writes_on_and_audited_as_denied_on_the_mcp_surface()
 {
    let (app, commands) = cancelling(&writes_on());
    let log = CapturedLog::default();
    let _guard = log.guard();

    let reply = call_tool(
        &app,
        &viewer_token(),
        "cancel_call",
        json!({"call_id": CALL, "reason": "x"}),
    )
    .await;

    let result = result_of(&reply);
    assert_eq!(result["isError"], json!(true));
    assert!(
        text_of(&result).starts_with("403 Forbidden"),
        "{}",
        text_of(&result)
    );
    assert_eq!(commands.received().len(), 0);
    let denied = lines(&log, "control.denied");
    assert_eq!(denied.len(), 1, "{denied:?}");
    assert!(
        denied[0].contains(" surface=mcp subject=ann "),
        "{}",
        denied[0]
    );
}

#[tokio::test]
async fn an_operator_cancels_a_call_with_writes_on_and_both_the_cancel_and_the_tool_call_are_audited_as_mcp()
 {
    let (app, commands) = cancelling(&writes_on());
    let log = CapturedLog::default();
    let _guard = log.guard();

    let reply = call_tool(
        &app,
        &operator_token(),
        "cancel_call",
        json!({"call_id": CALL, "reason": "stuck"}),
    )
    .await;

    let result = result_of(&reply);
    assert_ne!(result["isError"], json!(true), "{result}");
    assert_eq!(result["structuredContent"]["callId"], json!(CALL));
    let received = commands.received();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].1, "control:olga");
    assert!(
        format!("{:?}", received[0].2).contains("stuck"),
        "{:?}",
        received[0].2
    );
    let cancelled = lines(&log, "call.cancelled");
    assert_eq!(cancelled.len(), 1, "{cancelled:?}");
    assert!(
        cancelled[0].contains(" surface=mcp subject=olga "),
        "{}",
        cancelled[0]
    );
    let called = lines(&log, "mcp.tool_called");
    assert_eq!(called.len(), 1, "{called:?}");
    assert!(
        called[0].contains(" surface=mcp subject=olga ")
            && called[0].contains(" outcome=accepted "),
        "{}",
        called[0]
    );
}

#[tokio::test]
async fn a_read_tool_answers_what_its_route_answers_and_is_audited_with_the_surface_mcp() {
    let (app, queries) = listing();
    let log = CapturedLog::default();
    let _guard = log.guard();

    let reply = call_tool(
        &app,
        &viewer_token(),
        "list_calls",
        json!({"state": "NON_TERMINAL", "limit": 3}),
    )
    .await;

    let result = result_of(&reply);
    assert_ne!(result["isError"], json!(true), "{result}");
    assert_eq!(
        result["structuredContent"]["items"][0]["callId"],
        json!(CALL)
    );
    assert_eq!(
        serde_json::from_str::<Value>(&text_of(&result)).unwrap(),
        result["structuredContent"]
    );
    let asked = queries.received();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].1.limit.get(), 3);
    let called = lines(&log, "mcp.tool_called");
    assert_eq!(called.len(), 1, "{called:?}");
    assert!(
        called[0].contains(" surface=mcp subject=ann client_id= ip=10.0.0.1 action=mcp.tool_called target=list_calls outcome=accepted "),
        "{}",
        called[0]
    );
}

#[tokio::test]
async fn every_tool_call_is_audited_whether_it_was_answered_refused_or_unknown() {
    let (app, _queries) = listing();
    let log = CapturedLog::default();
    let _guard = log.guard();
    let token = viewer_token();

    call_tool(&app, &token, "list_calls", json!({})).await;
    call_tool(&app, &token, "list_calls", json!({"colour": "red"})).await;
    call_tool(&app, &token, "get_config", json!({})).await;
    call_tool(&app, &token, "get_call_payload", json!({})).await;

    let targets: Vec<String> = lines(&log, "mcp.tool_called")
        .iter()
        .map(|line| {
            let (_, after) = line.split_once(" target=").unwrap();
            let (target, rest) = after.split_once(' ').unwrap();
            let (outcome, _) = rest
                .strip_prefix("outcome=")
                .unwrap()
                .split_once(' ')
                .unwrap();
            format!("{target}:{outcome}")
        })
        .collect();
    assert_eq!(
        targets,
        [
            "list_calls:accepted",
            "list_calls:denied",
            "get_config:denied",
            "get_call_payload:denied",
        ]
    );
}

#[tokio::test]
async fn a_tool_the_role_lacks_is_refused_by_its_route_and_audited_as_a_denial() {
    let app = nothing_to_reach();
    let log = CapturedLog::default();
    let _guard = log.guard();

    let reply = call_tool(&app, &viewer_token(), "get_config", json!({})).await;

    let result = result_of(&reply);
    assert_eq!(result["isError"], json!(true));
    assert!(
        text_of(&result).starts_with("403 Forbidden"),
        "{}",
        text_of(&result)
    );
    assert_eq!(lines(&log, "control.denied").len(), 1);
}

#[tokio::test]
async fn an_unknown_tool_is_a_protocol_error_naming_it() {
    let reply = call_tool(
        &nothing_to_reach(),
        &viewer_token(),
        "get_call_payload",
        json!({}),
    )
    .await;

    assert_eq!(reply.json()["error"]["code"], json!(-32602));
    assert_eq!(
        reply.json()["error"]["message"],
        json!("there is no tool `get_call_payload`")
    );
}

#[tokio::test]
async fn bad_arguments_are_a_tool_error_naming_the_argument_and_reach_no_route() {
    let reply = call_tool(&nothing_to_reach(), &viewer_token(), "get_call", json!({})).await;

    let result = result_of(&reply);
    assert_eq!(result["isError"], json!(true));
    assert_eq!(text_of(&result), "`get_call` needs the argument `call_id`");
}

#[tokio::test]
async fn a_request_without_a_token_is_a_401_that_names_the_resource_metadata() {
    let app = challenging_with_resource_metadata(nothing_to_reach(), BASE);

    let reply = rpc(&app, None, "tools/list", json!({})).await;

    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        reply.headers["www-authenticate"],
        format!("Bearer resource_metadata=\"{BASE}/.well-known/oauth-protected-resource\"")
    );
}

#[tokio::test]
async fn a_token_that_grants_no_role_is_refused_at_the_endpoint_and_audited_as_a_denial() {
    let app = nothing_to_reach();
    let log = CapturedLog::default();

    let reply = {
        let _guard = log.guard();
        rpc(&app, Some(&roleless_token()), "tools/list", json!({})).await
    };

    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert!(log.text().contains("action=control.denied"));
    assert!(log.text().contains("surface=mcp"));
}

#[tokio::test]
async fn a_forged_token_is_a_401_that_names_the_resource_metadata_too() {
    let app = challenging_with_resource_metadata(nothing_to_reach(), BASE);

    let reply = rpc(&app, Some(&forged_token()), "tools/list", json!({})).await;

    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert!(
        reply.headers["www-authenticate"]
            .to_str()
            .unwrap()
            .contains("resource_metadata=")
    );
}

#[tokio::test]
async fn a_401_of_the_admin_api_carries_the_resource_metadata_once_the_challenge_is_set() {
    let app = challenging_with_resource_metadata(nothing_to_reach(), BASE);
    let admin = crate::admin_api::test_support::app_over(unreachable_reads());
    let admin = challenging_with_resource_metadata(admin, BASE);

    let reply = send(&admin, Method::GET, "/api/v1/me", &[], None, [10, 0, 0, 1]).await;

    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert!(
        reply.headers["www-authenticate"]
            .to_str()
            .unwrap()
            .contains("resource_metadata=")
    );
    drop(app);
}

#[tokio::test]
async fn without_the_challenge_a_401_says_only_bearer() {
    let reply = rpc(&nothing_to_reach(), None, "tools/list", json!({})).await;

    assert_eq!(reply.headers["www-authenticate"], "Bearer");
}

#[tokio::test]
async fn the_resource_metadata_names_the_resource_and_the_issuers_and_asks_no_token() {
    let app = nothing_to_reach();

    for path in [
        "/.well-known/oauth-protected-resource",
        "/.well-known/oauth-protected-resource/mcp",
    ] {
        let reply = send(&app, Method::GET, path, &[], None, [10, 0, 0, 1]).await;

        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert_eq!(
            reply.json(),
            json!({
                "resource": format!("{BASE}/mcp"),
                "authorization_servers": ["https://login.acme.com"],
                "bearer_methods_supported": ["header"],
            })
        );
    }
}

#[tokio::test]
async fn the_endpoint_is_never_cached() {
    let reply = rpc(
        &nothing_to_reach(),
        Some(&viewer_token()),
        "tools/list",
        json!({}),
    )
    .await;

    assert_eq!(reply.headers["cache-control"], "no-store");
}

#[tokio::test]
async fn an_address_in_x_forwarded_for_is_believed_only_from_a_trusted_peer() {
    let (calls, _q) = scripted_read::<(CallFilter, Page), Paged<CallSummary>>(|| {
        Ok(Paged {
            items: Vec::new(),
            next: None,
        })
    });
    let setup = Setup {
        networks: vec!["10.0.0.0/8"],
        ..Setup::default()
    };
    let app = app(
        &setup,
        AdminReads {
            calls,
            ..unreachable_reads()
        },
        unreachable_writes(),
    );
    let log = CapturedLog::default();
    let _guard = log.guard();
    let token = viewer_token();
    let forwarded = [("x-forwarded-for", "203.0.113.9".to_owned())];
    let params = json!({"name": "list_calls", "arguments": {}});

    rpc_from(
        &app,
        Some(&token),
        "tools/call",
        params.clone(),
        &forwarded,
        [10, 0, 0, 1],
    )
    .await;
    rpc_from(
        &app,
        Some(&token),
        "tools/call",
        params,
        &forwarded,
        [198, 51, 100, 7],
    )
    .await;

    let ips: Vec<String> = lines(&log, "mcp.tool_called")
        .iter()
        .map(|line| {
            line.split_once(" ip=")
                .unwrap()
                .1
                .split(' ')
                .next()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(ips, ["203.0.113.9", "198.51.100.7"]);
}

#[tokio::test]
async fn a_host_the_endpoint_does_not_answer_to_is_refused() {
    let setup = Setup {
        allowed_hosts: vec!["ostrel.acme.example".to_owned()],
        ..Setup::default()
    };
    let app = app(&setup, unreachable_reads(), unreachable_writes());

    let rebound = rpc_from(
        &app,
        Some(&viewer_token()),
        "tools/list",
        json!({}),
        &[("host", "evil.example".to_owned())],
        [10, 0, 0, 1],
    )
    .await;
    let proper = rpc(&app, Some(&viewer_token()), "tools/list", json!({})).await;

    assert_eq!(rebound.status, StatusCode::FORBIDDEN);
    assert_eq!(proper.status, StatusCode::OK);
}

#[tokio::test]
async fn the_server_names_itself_and_says_it_offers_tools() {
    let reply = rpc(
        &nothing_to_reach(),
        Some(&viewer_token()),
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}),
    )
    .await;

    let result = result_of(&reply);
    assert_eq!(result["serverInfo"]["name"], json!("ostrel"));
    assert!(result["capabilities"]["tools"].is_object());
    assert!(
        result["instructions"]
            .as_str()
            .unwrap()
            .contains("never available")
    );
}

fn recorded_tool_calls(log: &CapturedLog) -> Vec<String> {
    lines(log, "mcp.tool_called")
}

#[tokio::test]
async fn a_tool_name_or_an_argument_name_of_any_length_is_recorded_and_echoed_clipped() {
    let (app, _queries) = listing();
    let log = CapturedLog::default();
    let _guard = log.guard();
    let oversized = "x".repeat(200_000);

    let unknown = call_tool(&app, &viewer_token(), &oversized, json!({})).await;
    let argument = call_tool(
        &app,
        &viewer_token(),
        "list_calls",
        json!({ oversized.clone(): 1 }),
    )
    .await;

    for line in recorded_tool_calls(&log) {
        assert!(line.len() < 1_000, "{} bytes in a record", line.len());
    }
    assert_eq!(recorded_tool_calls(&log).len(), 2);
    assert!(
        unknown.body.len() < 1_000,
        "{} bytes answered",
        unknown.body.len()
    );
    assert!(
        argument.body.len() < 1_000,
        "{} bytes answered",
        argument.body.len()
    );
    assert!(recorded_tool_calls(&log)[0].contains("truncated"));
}

#[tokio::test]
async fn a_tool_the_route_refuses_with_a_4xx_is_audited_as_denied_with_the_status() {
    let app = nothing_to_reach();
    let log = CapturedLog::default();
    let _guard = log.guard();

    let reply = call_tool(
        &app,
        &viewer_token(),
        "get_call",
        json!({"call_id": "not-a-call"}),
    )
    .await;

    assert_eq!(result_of(&reply)["isError"], json!(true));
    let records = recorded_tool_calls(&log);
    assert_eq!(records.len(), 1, "{records:?}");
    assert!(records[0].contains("outcome=denied "), "{}", records[0]);
    assert!(records[0].contains("status=404"), "{}", records[0]);
}

#[tokio::test]
async fn a_request_body_is_taken_up_to_sixteen_mebibytes_and_refused_beyond() {
    let (app, _queries) = listing();
    let token = viewer_token();

    let within = call_tool(
        &app,
        &token,
        "list_calls",
        json!({"op": "x".repeat(5 * 1024 * 1024)}),
    )
    .await;
    let beyond = call_tool(
        &app,
        &token,
        "list_calls",
        json!({"op": "x".repeat(17 * 1024 * 1024)}),
    )
    .await;

    assert_eq!(
        within.status,
        StatusCode::OK,
        "a body the Admin API would take is taken"
    );
    assert_eq!(beyond.status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn without_a_public_url_no_resource_metadata_is_served() {
    let app = app(
        &Setup {
            unnamed: true,
            ..Setup::default()
        },
        unreachable_reads(),
        unreachable_writes(),
    );

    let metadata = send(
        &app,
        Method::GET,
        "/.well-known/oauth-protected-resource",
        &[],
        None,
        [10, 0, 0, 1],
    )
    .await;

    assert_eq!(metadata.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_cancel_whose_client_went_away_still_has_its_tool_call_recorded() {
    let (cancel, hold) = held_write(|| {
        Ok(Some(CancelAnswer {
            call_id: CALL.parse().unwrap(),
            outcome: None,
            made: true,
            trace_id: String::new(),
            span_id: String::new(),
        }))
    });
    let app = app(
        &writes_on(),
        unreachable_reads(),
        AdminWrites {
            cancel,
            ..unreachable_writes()
        },
    );
    let log = CapturedLog::default();
    let _guard = log.guard();
    let token = operator_token();
    let asking = tokio::spawn({
        let app = app.clone();
        async move {
            call_tool(
                &app,
                &token,
                "cancel_call",
                json!({"call_id": CALL, "reason": "stuck"}),
            )
            .await
        }
    });
    hold.entered().await;

    asking.abort();
    assert!(asking.await.is_err_and(|error| error.is_cancelled()));
    hold.release();

    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while recorded_tool_calls(&log).is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the record of the call is written though its client went away");
}

#[tokio::test]
async fn each_tool_a_role_lacks_is_refused_by_its_route_and_audited_as_denied() {
    for (tool, arguments, role, token) in [
        (
            "get_dedup_record",
            json!({"op": "acme.orders.v1.Orders/Create", "scope": "s", "key": "k"}),
            "viewer",
            viewer_token(),
        ),
        ("get_config", json!({}), "operator", operator_token()),
        ("list_audit", json!({}), "viewer", viewer_token()),
        ("list_audit", json!({}), "operator", operator_token()),
    ] {
        let app = nothing_to_reach();
        let log = CapturedLog::default();
        let _guard = log.guard();

        let reply = call_tool(&app, &token, tool, arguments).await;

        let result = result_of(&reply);
        assert_eq!(result["isError"], json!(true), "{tool} as {role}");
        assert!(
            text_of(&result).starts_with("403"),
            "{tool} as {role}: {}",
            text_of(&result)
        );
        let records = recorded_tool_calls(&log);
        assert_eq!(records.len(), 1, "{tool} as {role}");
        assert!(
            records[0].contains("outcome=denied "),
            "{tool} as {role}: {}",
            records[0]
        );
    }
}

#[tokio::test]
async fn an_id_that_carries_a_path_or_a_query_reaches_only_the_route_the_tool_names() {
    let app = nothing_to_reach();
    let log = CapturedLog::default();
    let _guard = log.guard();

    for (tool, arguments) in [
        ("get_call", json!({"call_id": "x/payload"})),
        ("get_call", json!({"call_id": "../ops"})),
        ("get_contract", json!({"package": "a?x=1&y"})),
        ("get_contract", json!({"package": "a/revisions/1"})),
        ("get_op_policy", json!({"op": "a/../../config"})),
    ] {
        let reply = call_tool(&app, &viewer_token(), tool, arguments.clone()).await;

        let result = result_of(&reply);
        assert_eq!(result["isError"], json!(true), "{tool} {arguments}");
        assert!(
            text_of(&result).starts_with("404"),
            "{tool} {arguments}: {}",
            text_of(&result)
        );
    }
    assert_eq!(recorded_tool_calls(&log).len(), 5);
}

async fn post_raw(
    app: &Router,
    method: Method,
    headers: &[(&str, String)],
    body: Option<Value>,
) -> Reply {
    let mut all = vec![
        ("content-type", "application/json".to_owned()),
        ("accept", "application/json, text/event-stream".to_owned()),
        ("host", "ostrel.acme.example".to_owned()),
        (
            "authorization",
            format!("Bearer {}", viewer_token().expose()),
        ),
    ];
    all.extend(headers.iter().cloned());
    send(app, method, "/mcp", &all, body, [10, 0, 0, 1]).await
}

#[tokio::test]
async fn the_endpoint_has_no_session_and_no_stream() {
    let app = nothing_to_reach();
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}});

    let get = post_raw(&app, Method::GET, &[], None).await;
    let delete = post_raw(&app, Method::DELETE, &[], None).await;
    let with_session = post_raw(
        &app,
        Method::POST,
        &[("mcp-session-id", "a-session-nobody-opened".to_owned())],
        Some(list.clone()),
    )
    .await;
    let plain = post_raw(&app, Method::POST, &[], Some(list)).await;

    assert_eq!(get.status, StatusCode::METHOD_NOT_ALLOWED, "{}", get.body);
    assert!(
        delete.status.is_client_error(),
        "DELETE {}: {}",
        delete.status,
        delete.body
    );
    assert_eq!(with_session.status, plain.status, "{}", with_session.body);
    assert!(
        plain.headers.get("mcp-session-id").is_none(),
        "no session is opened: {:?}",
        plain.headers
    );
}

#[tokio::test]
async fn a_batch_is_refused_and_a_notification_is_accepted_with_nothing_to_say() {
    let app = nothing_to_reach();
    let batch = json!([
        {"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}
    ]);
    let notification = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});

    let batched = post_raw(&app, Method::POST, &[], Some(batch)).await;
    let notified = post_raw(&app, Method::POST, &[], Some(notification)).await;

    assert!(
        batched.status.is_client_error(),
        "{}: {}",
        batched.status,
        batched.body
    );
    assert!(!batched.body.contains("\"tools\""), "{}", batched.body);
    assert_eq!(notified.status, StatusCode::ACCEPTED, "{}", notified.body);
    assert_eq!(notified.body, "");
}
