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
