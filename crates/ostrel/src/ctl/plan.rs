//! What each command asks of the Admin API, and how its answer is laid out.

use serde_json::Value;

use super::args::{ConfigCommand, ContractsCommand, CtlCommand, NodesCommand, OpsCommand};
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

const CONTRACTS: &[Column] = &[
    Column::text("PACKAGE", "package"),
    Column::text("REVISION", "revision"),
    Column::text("HASH", "contentHash"),
    Column::text("PUSHED_BY", "pushedBy"),
    Column::time("PUSHED", "pushedAtUnixUs"),
    Column::text("FORCED", "forced"),
    Column::text("OPS", "opCount"),
    Column::text("DEPRECATED", "deprecatedOpCount"),
];

const REVISIONS: &[Column] = &[
    Column::text("REVISION", "revision"),
    Column::text("HASH", "contentHash"),
    Column::text("PUSHED_BY", "pushedBy"),
    Column::time("PUSHED", "pushedAtUnixUs"),
    Column::text("FORCED", "forced"),
];

const OPS: &[Column] = &[
    Column::text("OP", "op"),
    Column::text("CONTRACT", "contract"),
    Column::text("REVISION", "revision"),
    Column::text("PATTERN", "pattern"),
    Column::text("DEPRECATED", "deprecated"),
    Column::text("VALID", "valid"),
    Column::text("GROUPS", "liveGroups"),
    Column::text("REGISTRATIONS", "liveRegistrations"),
];

/// A name as one segment of a path: everything but the characters a name is made of is percent-encoded, the
/// `/` of an op id included.
pub(crate) fn segment(name: &str) -> String {
    name.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(byte).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

fn single(
    method: Method,
    path: String,
    query: Vec<(&'static str, String)>,
    layout: Layout,
) -> Plan {
    Plan {
        fetch: Fetch::One {
            method,
            path,
            query,
            body: None,
        },
        layout,
    }
}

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
        } => single(
            Method::Get,
            "/api/v1/config".to_owned(),
            Vec::new(),
            Layout::Document,
        ),
        CtlCommand::Contracts { command } => contracts(command),
        CtlCommand::Ops { command } => match command {
            OpsCommand::List(list) => listing("/api/v1/ops", list.limit, Layout::Rows(OPS)),
            OpsCommand::Get { op } => single(
                Method::Get,
                format!("/api/v1/ops/{}", segment(op)),
                Vec::new(),
                Layout::Detail,
            ),
        },
    }
}

fn contracts(command: &ContractsCommand) -> Plan {
    let contract = |package: &str| format!("/api/v1/contracts/{}", segment(package));
    match command {
        ContractsCommand::List(list) => {
            listing("/api/v1/contracts", list.limit, Layout::Rows(CONTRACTS))
        }
        ContractsCommand::Get { package } => {
            single(Method::Get, contract(package), Vec::new(), Layout::Detail)
        }
        ContractsCommand::Revisions { package, list } => listing(
            &format!("{}/revisions", contract(package)),
            list.limit,
            Layout::Rows(REVISIONS),
        ),
        ContractsCommand::Diff {
            package,
            revision,
            against,
        } => single(
            Method::Get,
            format!("{}/revisions/{revision}/diff", contract(package)),
            vec![("against", against.to_string())],
            Layout::Detail,
        ),
        ContractsCommand::Delete { package } => single(
            Method::Delete,
            contract(package),
            Vec::new(),
            Layout::Detail,
        ),
    }
}

#[cfg(test)]
#[path = "plan_test.rs"]
mod plan_test;
