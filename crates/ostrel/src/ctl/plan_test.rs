use super::*;

use clap::Parser as _;

use crate::cli::{Cli, Command};

fn planned(arguments: &[&str]) -> Plan {
    let cli = Cli::try_parse_from(std::iter::once("ostrel").chain(arguments.iter().copied()))
        .expect("the arguments parse");
    let Command::Ctl(args) = cli.command else {
        panic!("not a ctl command");
    };
    plan(&args.command)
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
    match planned(arguments).fetch {
        Fetch::One {
            method,
            path,
            query,
            body: None,
        } => (method, path, query),
        other => panic!("not a bodiless single request: {other:?}"),
    }
}

fn list_of(arguments: &[&str]) -> String {
    match planned(arguments).fetch {
        Fetch::List { path, .. } => path,
        other => panic!("not a list: {other:?}"),
    }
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
