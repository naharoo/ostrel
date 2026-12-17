//! The MCP endpoint of a dev node, asked over HTTP as a client would: it lists the read tools, answers a read, and
//! offers neither a payload, a push, nor a cancel.

use ostrel_e2e::dev_node::DevNode;
use serde_json::{Value, json};

use crate::support::{Test, node_binary};

async fn rpc(
    node: &DevNode,
    method: &str,
    params: Value,
) -> Result<Value, Box<dyn std::error::Error>> {
    let answer = reqwest::Client::new()
        .post(format!("{}/mcp", node.control_url()))
        .header("accept", "application/json, text/event-stream")
        .bearer_auth("any-token-at-all")
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
        .send()
        .await?;
    assert_eq!(answer.status().as_u16(), 200);
    Ok(answer.json().await?)
}

#[tokio::test]
async fn a_dev_node_lists_the_read_tools_and_offers_no_payload_push_or_cancel() -> Test {
    let node = DevNode::start(&node_binary()).await?;

    let listed = rpc(&node, "tools/list", json!({})).await?;

    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .expect("tools are listed")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert_eq!(names.len(), 13, "{names:?}");
    assert!(names.contains(&"list_calls"));
    for withheld in ["cancel_call", "get_call_payload", "push_contract"] {
        assert!(!names.contains(&withheld), "{withheld}");
    }
    Ok(())
}

#[tokio::test]
async fn a_dev_node_answers_a_read_tool_and_refuses_the_cancel_by_name() -> Test {
    let node = DevNode::start(&node_binary()).await?;

    let called = rpc(
        &node,
        "tools/call",
        json!({"name": "list_calls", "arguments": {}}),
    )
    .await?;
    let cancelled = rpc(
        &node,
        "tools/call",
        json!({"name": "cancel_call", "arguments": {"call_id": "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01", "reason": "x"}}),
    )
    .await?;

    assert_eq!(
        called["result"]["structuredContent"]["items"],
        json!([]),
        "{called}"
    );
    assert_eq!(cancelled["result"]["isError"], json!(true));
    assert_eq!(
        cancelled["result"]["content"][0]["text"],
        json!("`cancel_call` is not available: `control.mcp.allow_writes` is false")
    );
    Ok(())
}

#[tokio::test]
async fn a_cross_site_form_post_of_a_tool_call_to_a_dev_node_is_refused_and_asks_nothing() -> Test {
    let node = DevNode::start(&node_binary()).await?;
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "list_calls", "arguments": {}}});

    for content_type in [
        "text/plain",
        "application/x-www-form-urlencoded",
        "multipart/form-data; boundary=x",
    ] {
        let answer = reqwest::Client::new()
            .post(format!("{}/mcp", node.control_url()))
            .header("accept", "application/json, text/event-stream")
            .header("content-type", content_type)
            .header("origin", "https://evil.example")
            .body(call.to_string())
            .send()
            .await?;
        let status = answer.status().as_u16();
        let body = answer.text().await?;

        assert!(
            (400..500).contains(&status),
            "{content_type}: {status} {body}"
        );
        assert!(
            !body.contains("structuredContent"),
            "{content_type}: {body}"
        );
    }
    Ok(())
}
