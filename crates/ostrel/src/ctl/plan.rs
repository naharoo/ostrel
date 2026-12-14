//! What each command asks of the Admin API, and how its answer is laid out.

use serde_json::Value;

use super::args::{ConfigCommand, CtlCommand, NodesCommand};
use super::render::Layout;
use super::table::Column;
use crate::control_client::Method;

/// How a command gets its answer.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Fetch {
    List {
        path: String,
        query: Vec<(&'static str, String)>,
        limit: Option<u16>,
    },
    One {
        method: Method,
        path: String,
        query: Vec<(&'static str, String)>,
        body: Option<Value>,
    },
}

pub(crate) struct Plan {
    pub fetch: Fetch,
    pub layout: Layout,
}

const NODES: &[Column] = &[
    Column::text("NODE", "nodeId"),
    Column::text("VERSION", "version"),
    Column::time("STARTED", "startedAtUnixUs"),
];

fn listing(path: &str, limit: Option<u16>, layout: Layout) -> Plan {
    Plan {
        fetch: Fetch::List {
            path: path.to_owned(),
            query: Vec::new(),
            limit,
        },
        layout,
    }
}

pub(crate) fn plan(command: &CtlCommand) -> Plan {
    match command {
        CtlCommand::Nodes {
            command: NodesCommand::List(list),
        } => listing("/api/v1/nodes", list.limit, Layout::Rows(NODES)),
        CtlCommand::Config {
            command: ConfigCommand::Get,
        } => Plan {
            fetch: Fetch::One {
                method: Method::Get,
                path: "/api/v1/config".to_owned(),
                query: Vec::new(),
                body: None,
            },
            layout: Layout::Document,
        },
    }
}

#[cfg(test)]
#[path = "plan_test.rs"]
mod plan_test;
