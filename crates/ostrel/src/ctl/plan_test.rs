use super::*;

use clap::Parser as _;

use crate::cli::{Cli, Command};

const NOW: i64 = 1_700_000_000_000_000;

fn planned(arguments: &[&str]) -> Plan {
    try_planned(arguments).expect("a plan")
}

fn try_planned(arguments: &[&str]) -> Result<Plan, String> {
    let cli = Cli::try_parse_from(std::iter::once("ostrel").chain(arguments.iter().copied()))
        .map_err(|usage| usage.to_string())?;
    let Command::Ctl(args) = cli.command else {
        panic!("not a ctl command");
    };
    plan(&args.command, NOW).map_err(|error| error.to_string())
}

#[test]
fn nodes_list_lists_the_nodes_route() {
    let planned = planned(&["ctl", "nodes", "list"]);

    assert_eq!(
        planned.fetch,
        Fetch::List {
            path: "/api/v1/nodes".to_owned(),
            query: Vec::new(),
            limit: None
        }
    );
    assert!(matches!(planned.layout, Layout::Rows(_)));
}

#[test]
fn a_limit_is_carried_to_the_list() {
    let planned = planned(&["ctl", "nodes", "list", "--limit", "9"]);

    assert_eq!(
        planned.fetch,
        Fetch::List {
            path: "/api/v1/nodes".to_owned(),
            query: Vec::new(),
            limit: Some(9)
        }
    );
}

#[test]
fn config_get_reads_the_config_route_and_prints_the_document() {
    let planned = planned(&["ctl", "config", "get"]);

    assert_eq!(
        planned.fetch,
        Fetch::One {
            method: Method::Get,
            path: "/api/v1/config".to_owned(),
            query: Vec::new(),
            body: None
        }
    );
    assert!(matches!(planned.layout, Layout::Document));
}

#[test]
fn a_segment_of_a_path_is_percent_encoded_but_for_the_characters_a_name_is_made_of() {
    assert_eq!(segment("acme.orders.v1/Create"), "acme.orders.v1%2FCreate");
    assert_eq!(segment("a-b_c.d~e"), "a-b_c.d~e");
    assert_eq!(segment("a b?c#d%e:f"), "a%20b%3Fc%23d%25e%3Af");
    assert_eq!(segment("é"), "%C3%A9");
}

fn one(arguments: &[&str]) -> (Method, String, Vec<(&'static str, String)>) {
    let Fetch::One {
        method,
        path,
        query,
        body: None,
    } = planned(arguments).fetch
    else {
        panic!("not a bodiless single request");
    };
    (method, path, query)
}

fn list_of(arguments: &[&str]) -> String {
    let Fetch::List { path, .. } = planned(arguments).fetch else {
        panic!("not a list");
    };
    path
}

#[test]
fn every_list_reads_its_route() {
    assert_eq!(list_of(&["ctl", "contracts", "list"]), "/api/v1/contracts");
    assert_eq!(
        list_of(&["ctl", "contracts", "revisions", "a.b"]),
        "/api/v1/contracts/a.b/revisions"
    );
    assert_eq!(list_of(&["ctl", "ops", "list"]), "/api/v1/ops");
}

#[test]
fn every_single_request_names_its_method_path_and_query() {
    assert_eq!(
        one(&["ctl", "contracts", "get", "a.b"]),
        (Method::Get, "/api/v1/contracts/a.b".to_owned(), vec![])
    );
    assert_eq!(
        one(&["ctl", "contracts", "diff", "a.b", "3", "2"]),
        (
            Method::Get,
            "/api/v1/contracts/a.b/revisions/3/diff".to_owned(),
            vec![("against", "2".to_owned())]
        )
    );
    assert_eq!(
        one(&["ctl", "contracts", "delete", "a.b"]),
        (Method::Delete, "/api/v1/contracts/a.b".to_owned(), vec![])
    );
    assert_eq!(
        one(&["ctl", "ops", "get", "a.b/C"]),
        (Method::Get, "/api/v1/ops/a.b%2FC".to_owned(), vec![])
    );
}

fn asked(arguments: &[&str]) -> (Method, String, Vec<(&'static str, String)>, Option<Value>) {
    let Fetch::One {
        method,
        path,
        query,
        body,
    } = planned(arguments).fetch
    else {
        panic!("not a single request");
    };
    (method, path, query, body)
}

fn listed(arguments: &[&str]) -> (String, Vec<(&'static str, String)>) {
    let Fetch::List { path, query, .. } = planned(arguments).fetch else {
        panic!("not a list");
    };
    (path, query)
}

fn pair(name: &'static str, value: &str) -> (&'static str, String) {
    (name, value.to_owned())
}

#[test]
fn registrations_filter_in_the_order_op_then_group_and_leave_out_what_was_not_given() {
    assert_eq!(
        listed(&["ctl", "registrations", "list"]),
        ("/api/v1/registrations".to_owned(), vec![])
    );
    assert_eq!(
        listed(&["ctl", "registrations", "list", "--group", "g", "--op", "o"]),
        (
            "/api/v1/registrations".to_owned(),
            vec![pair("op", "o"), pair("group", "g")]
        )
    );
    assert_eq!(
        asked(&["ctl", "registrations", "deregister", "r_1"]),
        (
            Method::Delete,
            "/api/v1/registrations/r_1".to_owned(),
            vec![],
            None
        )
    );
}

#[test]
fn calls_filter_by_op_state_and_tenant_with_the_state_in_its_wire_name() {
    assert_eq!(
        listed(&[
            "ctl",
            "calls",
            "list",
            "--tenant",
            "t",
            "--state",
            "non_terminal",
            "--op",
            "o"
        ]),
        (
            "/api/v1/calls".to_owned(),
            vec![
                pair("op", "o"),
                pair("state", "NON_TERMINAL"),
                pair("tenant", "t")
            ]
        )
    );
}

#[test]
fn a_call_is_read_and_cancelled_at_its_own_routes() {
    assert_eq!(
        asked(&["ctl", "calls", "get", "c_1"]),
        (Method::Get, "/api/v1/calls/c_1".to_owned(), vec![], None)
    );
    assert_eq!(
        asked(&["ctl", "calls", "cancel", "c_1", "--reason", "why"]),
        (
            Method::Post,
            "/api/v1/calls/c_1:cancel".to_owned(),
            vec![],
            Some(serde_json::json!({"reason": "why"}))
        )
    );
}

#[test]
fn a_bulk_cancel_carries_the_filters_given_and_the_reason() {
    let Fetch::Bulk { path, body, all } = planned(&[
        "ctl",
        "calls",
        "cancel-bulk",
        "--tenant",
        "t",
        "--reason",
        "r",
    ])
    .fetch
    else {
        panic!("not a bulk cancel");
    };

    assert_eq!(path, "/api/v1/calls:cancel");
    assert_eq!(body, serde_json::json!({"tenant": "t", "reason": "r"}));
    assert!(!all);
}

#[test]
fn a_bulk_cancel_with_no_filter_is_refused_naming_the_four() {
    assert_eq!(
        try_planned(&["ctl", "calls", "cancel-bulk", "--reason", "r"]).err(),
        Some(
            "cancel-bulk needs at least one filter: --op, --client-id, --tenant or --state"
                .to_owned()
        )
    );
}

#[test]
fn each_filter_alone_is_enough_for_a_bulk_cancel() {
    for filter in [
        ["--op", "o"],
        ["--client-id", "c"],
        ["--tenant", "t"],
        ["--state", "queued"],
    ] {
        assert!(
            try_planned(&[
                "ctl",
                "calls",
                "cancel-bulk",
                filter[0],
                filter[1],
                "--reason",
                "r"
            ])
            .is_ok(),
            "{filter:?}"
        );
    }
}

#[test]
fn a_dedup_record_is_asked_by_op_scope_and_key() {
    assert_eq!(
        asked(&[
            "ctl", "dedup", "get", "--key", "k", "--op", "o", "--scope", "s"
        ]),
        (
            Method::Get,
            "/api/v1/dedup".to_owned(),
            vec![pair("op", "o"), pair("scope", "s"), pair("key", "k")],
            None
        )
    );
}

#[test]
fn the_audit_since_is_the_duration_before_now_and_never_before_the_epoch() {
    assert_eq!(
        listed(&["ctl", "audit", "list", "--since", "1h"]),
        (
            "/api/v1/audit".to_owned(),
            vec![pair("since", "1699996400000000")]
        )
    );
    assert_eq!(
        listed(&["ctl", "audit", "list"]),
        ("/api/v1/audit".to_owned(), vec![])
    );
    assert_eq!(
        listed(&["ctl", "audit", "list", "--since", "30000d"]),
        ("/api/v1/audit".to_owned(), vec![pair("since", "0")])
    );
}

#[test]
fn whoami_asks_the_me_route_and_prints_one_object() {
    let planned = planned(&["ctl", "whoami"]);

    assert_eq!(
        planned.fetch,
        Fetch::One {
            method: Method::Get,
            path: "/api/v1/me".to_owned(),
            query: Vec::new(),
            body: None,
        }
    );
    assert!(matches!(planned.layout, Layout::Detail));
}

#[test]
fn login_and_logout_have_no_request_to_plan() {
    for name in ["login", "logout"] {
        assert_eq!(
            try_planned(&["ctl", name]).err(),
            Some("`login` and `logout` ask the control plane for nothing".to_owned())
        );
    }
}

#[test]
fn a_name_of_one_dot_or_two_is_refused_before_any_request_wherever_a_path_takes_it() {
    for name in [".", ".."] {
        for arguments in [
            vec!["ctl", "ops", "get", name],
            vec!["ctl", "registrations", "deregister", name],
            vec!["ctl", "calls", "get", name],
            vec!["ctl", "calls", "cancel", name, "--reason", "why"],
            vec!["ctl", "contracts", "get", name],
            vec!["ctl", "contracts", "revisions", name],
            vec!["ctl", "contracts", "diff", name, "3", "2"],
            vec!["ctl", "contracts", "delete", name],
        ] {
            assert_eq!(
                try_planned(&arguments).err(),
                Some(format!(
                    "`{name}` is not accepted as a name: a path resolves it as a dot segment, so the request would go to another route"
                )),
                "{arguments:?}"
            );
        }
    }
}

#[test]
fn a_name_that_only_contains_dots_is_still_a_name() {
    assert_eq!(
        one(&["ctl", "contracts", "get", "..."]).1,
        "/api/v1/contracts/..."
    );
    assert_eq!(
        one(&["ctl", "contracts", "get", "a.."]).1,
        "/api/v1/contracts/a.."
    );
}
