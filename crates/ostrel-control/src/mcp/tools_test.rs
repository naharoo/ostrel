use axum::http::Method;
use ostrel_auth::control::ControlRole;
use serde_json::{Value, json};

use super::*;

fn args(value: Value) -> Args {
    let Value::Object(args) = value else {
        panic!("the arguments are not an object")
    };
    args
}

fn tool(name: &str) -> &'static Tool {
    TOOLS
        .iter()
        .chain(WRITE_TOOLS)
        .find(|tool| tool.name == name)
        .unwrap_or_else(|| panic!("no tool {name}"))
}

/// Arguments that satisfy every tool's required parameters.
fn sample() -> Args {
    args(json!({
        "package": "acme.billing.v1", "from": "1", "to": "2", "descriptor_set": "AAAA",
        "op": "acme.billing.v1.Invoices/Issue", "call_id": "c_1", "reason": "r",
        "scope": "s", "key": "k",
    }))
}

fn sample_for(tool: &Tool) -> Args {
    let mut given = Args::new();
    let schema = tool.input_schema();
    let wanted = schema
        .get("required")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for name in wanted {
        let name = name.as_str().unwrap();
        given.insert(name.to_owned(), sample()[name].clone());
    }
    given
}

#[test]
fn the_read_tools_are_the_thirteen_the_spec_names_and_the_one_write_is_apart() {
    let names: Vec<&str> = TOOLS.iter().map(|tool| tool.name).collect();

    assert_eq!(
        names,
        [
            "list_contracts",
            "get_contract",
            "diff_revisions",
            "check_contract",
            "list_ops",
            "get_op_policy",
            "list_registrations",
            "list_calls",
            "get_call",
            "get_dedup_record",
            "list_nodes",
            "get_config",
            "list_audit",
        ]
    );
    let writes: Vec<&str> = WRITE_TOOLS.iter().map(|tool| tool.name).collect();
    assert_eq!(writes, ["cancel_call"]);
}

#[test]
fn no_tool_reads_a_payload_or_pushes_a_contract() {
    for tool in TOOLS.iter().chain(WRITE_TOOLS) {
        let plan = tool.plan(&sample_for(tool)).unwrap();

        assert!(
            !tool.name.contains("payload") && !tool.name.contains("push"),
            "{}",
            tool.name
        );
        assert!(
            !plan.target.contains("payload"),
            "{}: {}",
            tool.name,
            plan.target
        );
        assert!(
            !plan.target.contains(":push"),
            "{}: {}",
            tool.name,
            plan.target
        );
        assert!(
            !plan.target.contains("force"),
            "{}: {}",
            tool.name,
            plan.target
        );
    }
}

#[test]
fn only_the_cancel_changes_anything() {
    for tool in TOOLS {
        let plan = tool.plan(&sample_for(tool)).unwrap();
        let reads = plan.method == Method::GET;
        let check = tool.name == "check_contract" && plan.method == Method::POST;

        assert!(reads || check, "{} asks {:?}", tool.name, plan.method);
    }
    let cancel = tool("cancel_call")
        .plan(&sample_for(tool("cancel_call")))
        .unwrap();
    assert_eq!(cancel.method, Method::POST);
}

#[test]
fn every_tool_and_every_argument_says_what_it_is_for() {
    for tool in TOOLS.iter().chain(WRITE_TOOLS) {
        assert!(
            tool.description().len() > 40,
            "{} has too short a description",
            tool.name
        );
        let schema = tool.input_schema();
        for (name, property) in schema["properties"].as_object().unwrap() {
            let described = property["description"]
                .as_str()
                .is_some_and(|text| text.len() > 10);
            assert!(described, "{}.{name} is not described", tool.name);
        }
    }
}

#[test]
fn a_read_tool_says_it_reads_and_names_the_role_it_needs() {
    assert!(tool("get_call").description().contains("Read-only"));
    assert!(tool("get_call").description().contains("`viewer`"));
    assert!(tool("get_config").description().contains("`admin`"));
    assert!(!tool("cancel_call").description().contains("Read-only"));
}

#[test]
fn each_tool_has_the_role_of_its_route() {
    let roles: Vec<(&str, ControlRole)> = TOOLS
        .iter()
        .chain(WRITE_TOOLS)
        .filter(|tool| tool.role != ControlRole::Viewer)
        .map(|tool| (tool.name, tool.role))
        .collect();

    assert_eq!(
        roles,
        [
            ("get_dedup_record", ControlRole::Operator),
            ("get_config", ControlRole::Admin),
            ("list_audit", ControlRole::Admin),
            ("cancel_call", ControlRole::Operator),
        ]
    );
}

#[test]
fn list_calls_turns_its_filters_into_the_routes_query() {
    let plan = tool("list_calls")
        .plan(&args(
            json!({"op": "acme.orders.v1.Orders/Create", "state": "NON_TERMINAL", "limit": 5}),
        ))
        .unwrap();

    assert_eq!(
        plan.target,
        "/api/v1/calls?op=acme.orders.v1.Orders%2FCreate&state=NON_TERMINAL&limit=5"
    );
}

#[test]
fn an_op_id_in_a_path_is_percent_encoded() {
    let plan = tool("get_op_policy")
        .plan(&args(json!({"op": "acme.billing.v1.Invoices/Issue"})))
        .unwrap();

    assert_eq!(plan.target, "/api/v1/ops/acme.billing.v1.Invoices%2FIssue");
}

#[test]
fn diff_revisions_asks_the_route_for_the_newer_revision_against_the_older() {
    let plan = tool("diff_revisions")
        .plan(&args(
            json!({"package": "acme.billing.v1", "from": "1", "to": "3"}),
        ))
        .unwrap();

    assert_eq!(
        plan.target,
        "/api/v1/contracts/acme.billing.v1/revisions/3/diff?against=1"
    );
}

#[test]
fn check_contract_never_asks_for_a_force() {
    let plan = tool("check_contract")
        .plan(&args(
            json!({"package": "acme.billing.v1", "descriptor_set": "AAAA"}),
        ))
        .unwrap();

    assert_eq!(plan.target, "/api/v1/contracts:check");
    assert_eq!(
        plan.body,
        Some(json!({"package": "acme.billing.v1", "descriptor_set": "AAAA"}))
    );
    assert_eq!(
        tool("check_contract")
            .plan(&args(
                json!({"package": "p", "descriptor_set": "AAAA", "force": true})
            ))
            .unwrap_err(),
        "`check_contract` takes no argument `force`"
    );
}

#[test]
fn cancel_call_posts_the_cancel_of_the_call_with_its_reason() {
    let plan = tool("cancel_call")
        .plan(&args(
            json!({"call_id": "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01", "reason": "stuck"}),
        ))
        .unwrap();

    assert_eq!(
        plan.target,
        "/api/v1/calls/c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01:cancel"
    );
    assert_eq!(plan.body, Some(json!({"reason": "stuck"})));
}

#[test]
fn an_argument_the_tool_does_not_take_is_refused_naming_it() {
    assert_eq!(
        tool("list_nodes")
            .plan(&args(json!({"colour": "red"})))
            .unwrap_err(),
        "`list_nodes` takes no argument `colour`"
    );
}

#[test]
fn a_missing_required_argument_is_refused_naming_it() {
    assert_eq!(
        tool("get_call").plan(&args(json!({}))).unwrap_err(),
        "`get_call` needs the argument `call_id`"
    );
}

#[test]
fn an_argument_of_the_wrong_type_or_empty_is_refused_naming_it() {
    assert_eq!(
        tool("list_nodes")
            .plan(&args(json!({"limit": "ten"})))
            .unwrap_err(),
        "the argument `limit` is not a whole number"
    );
    assert_eq!(
        tool("list_nodes")
            .plan(&args(json!({"limit": -1})))
            .unwrap_err(),
        "the argument `limit` is not a count"
    );
    assert_eq!(
        tool("get_call")
            .plan(&args(json!({"call_id": 7})))
            .unwrap_err(),
        "the argument `call_id` is not text"
    );
    assert_eq!(
        tool("get_call")
            .plan(&args(json!({"call_id": ""})))
            .unwrap_err(),
        "the argument `call_id` is empty"
    );
}

#[test]
fn the_schema_of_a_tool_lists_what_it_requires_and_takes_nothing_else() {
    let schema = tool("diff_revisions").input_schema();

    assert_eq!(schema["required"], json!(["package", "from", "to"]));
    assert_eq!(schema["additionalProperties"], json!(false));
    assert!(tool("get_config").input_schema().get("required").is_none());
}
