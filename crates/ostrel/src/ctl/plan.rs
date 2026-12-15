//! What each command asks of the Admin API, and how its answer is laid out.

use ostrel_config::ConfigDuration;
use serde_json::Value;

use super::args::{
    AuditCommand, CallState, CallsCommand, ConfigCommand, ContractsCommand, CtlCommand,
    DedupCommand, ListArgs, NodesCommand, OpsCommand, RegistrationsCommand,
};
use super::error::CtlError;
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
    /// A bulk cancel: one request, or the same request until no call is left.
    Bulk {
        path: String,
        body: Value,
        all: bool,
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
    Column::text("HEALTH", "health"),
    Column::text("CONNECTIONS", "connections"),
    Column::text("SESSIONS", "sessions"),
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

const REGISTRATIONS: &[Column] = &[
    Column::text("REG", "regId"),
    Column::text("CLIENT", "clientId"),
    Column::text("NODE", "nodeId"),
    Column::text("GROUP", "group"),
    Column::list("OPS", "ops"),
    Column::text("CAPACITY", "capacity"),
    Column::text("CREDITS", "advertisedCredits"),
    Column::text("SDK", "sdk"),
    Column::duration("LEASE", "leaseTtlUs"),
    Column::time("EXPIRES", "leaseExpiresAtUnixUs"),
];

const CALLS: &[Column] = &[
    Column::text("CALL", "callId"),
    Column::text("OP", "op"),
    Column::text("STATE", "state"),
    Column::text("TENANT", "tenant"),
    Column::text("CLIENT", "clientId"),
    Column::time("ADMITTED", "admittedAtUnixUs"),
    Column::time("DEADLINE", "deadlineUnixUs"),
    Column::text("OUTCOME", "outcome.code"),
];

const AUDIT: &[Column] = &[
    Column::time("TIME", "atUnixUs"),
    Column::text("ACTOR", "actor.subject"),
    Column::text("ACTION", "action"),
    Column::text("TARGET", "target"),
    Column::text("OUTCOME", "outcome"),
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

/// A name as one segment of a path, refused where it is `.` or `..`, which the URL parser resolves as a dot
/// segment even when percent-encoded.
fn named(name: &str) -> Result<String, CtlError> {
    if name == "." || name == ".." {
        return Err(CtlError::DotSegment {
            name: name.to_owned(),
        });
    }
    Ok(segment(name))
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
    filtered(path, Vec::new(), limit, layout)
}

fn filtered(
    path: &str,
    filters: Vec<(&'static str, Option<String>)>,
    limit: Option<u16>,
    layout: Layout,
) -> Plan {
    Plan {
        fetch: Fetch::List {
            path: path.to_owned(),
            query: filters
                .into_iter()
                .filter_map(|(name, value)| value.map(|value| (name, value)))
                .collect(),
            limit,
        },
        layout,
    }
}

pub(crate) fn plan(command: &CtlCommand, now_unix_us: i64) -> Result<Plan, CtlError> {
    Ok(match command {
        CtlCommand::Login | CtlCommand::Logout => return Err(CtlError::NothingToAsk),
        CtlCommand::Whoami => single(
            Method::Get,
            "/api/v1/me".to_owned(),
            Vec::new(),
            Layout::Detail,
        ),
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
        CtlCommand::Contracts { command } => contracts(command)?,
        CtlCommand::Ops { command } => match command {
            OpsCommand::List(list) => listing("/api/v1/ops", list.limit, Layout::Rows(OPS)),
            OpsCommand::Get { op } => single(
                Method::Get,
                format!("/api/v1/ops/{}", named(op)?),
                Vec::new(),
                Layout::Detail,
            ),
        },
        CtlCommand::Registrations { command } => registrations(command)?,
        CtlCommand::Calls { command } => calls(command)?,
        CtlCommand::Dedup {
            command: DedupCommand::Get { op, scope, key },
        } => single(
            Method::Get,
            "/api/v1/dedup".to_owned(),
            vec![
                ("op", op.clone()),
                ("scope", scope.clone()),
                ("key", key.clone()),
            ],
            Layout::Detail,
        ),
        CtlCommand::Audit {
            command: AuditCommand::List { since, list },
        } => audit(since.map(ConfigDuration::as_duration), list, now_unix_us),
    })
}

fn registrations(command: &RegistrationsCommand) -> Result<Plan, CtlError> {
    Ok(match command {
        RegistrationsCommand::List { op, group, list } => filtered(
            "/api/v1/registrations",
            vec![("op", op.clone()), ("group", group.clone())],
            list.limit,
            Layout::Rows(REGISTRATIONS),
        ),
        RegistrationsCommand::Deregister { reg_id } => single(
            Method::Delete,
            format!("/api/v1/registrations/{}", named(reg_id)?),
            Vec::new(),
            Layout::Detail,
        ),
    })
}

fn calls(command: &CallsCommand) -> Result<Plan, CtlError> {
    let call = |id: &str| named(id).map(|id| format!("/api/v1/calls/{id}"));
    Ok(match command {
        CallsCommand::List {
            op,
            state,
            tenant,
            list,
        } => filtered(
            "/api/v1/calls",
            vec![
                ("op", op.clone()),
                ("state", state.map(wire)),
                ("tenant", tenant.clone()),
            ],
            list.limit,
            Layout::Rows(CALLS),
        ),
        CallsCommand::Get { call_id } => {
            single(Method::Get, call(call_id)?, Vec::new(), Layout::Detail)
        }
        CallsCommand::Cancel { call_id, reason } => Plan {
            fetch: Fetch::One {
                method: Method::Post,
                path: format!("{}:cancel", call(call_id)?),
                query: Vec::new(),
                body: Some(serde_json::json!({ "reason": reason })),
            },
            layout: Layout::Detail,
        },
        CallsCommand::CancelBulk {
            op,
            client_id,
            tenant,
            state,
            reason,
            all,
        } => {
            let filters = [
                ("op", op.clone()),
                ("client_id", client_id.clone()),
                ("tenant", tenant.clone()),
                ("state", state.map(wire)),
            ];
            let mut body = serde_json::Map::new();
            for (name, value) in filters {
                if let Some(value) = value {
                    body.insert(name.to_owned(), Value::String(value));
                }
            }
            if body.is_empty() {
                return Err(CtlError::NoFilter);
            }
            body.insert("reason".to_owned(), Value::String(reason.clone()));
            Plan {
                fetch: Fetch::Bulk {
                    path: "/api/v1/calls:cancel".to_owned(),
                    body: Value::Object(body),
                    all: *all,
                },
                layout: Layout::Detail,
            }
        }
    })
}

fn wire(state: CallState) -> String {
    state.wire_name().to_owned()
}

fn audit(since: Option<std::time::Duration>, list: &ListArgs, now_unix_us: i64) -> Plan {
    let since = since.map(|span| {
        let span_us = i64::try_from(span.as_micros()).unwrap_or(i64::MAX);
        now_unix_us.saturating_sub(span_us).max(0).to_string()
    });
    filtered(
        "/api/v1/audit",
        vec![("since", since)],
        list.limit,
        Layout::Rows(AUDIT),
    )
}

fn contracts(command: &ContractsCommand) -> Result<Plan, CtlError> {
    let contract = |package: &str| named(package).map(|name| format!("/api/v1/contracts/{name}"));
    Ok(match command {
        ContractsCommand::List(list) => {
            listing("/api/v1/contracts", list.limit, Layout::Rows(CONTRACTS))
        }
        ContractsCommand::Get { package } => {
            single(Method::Get, contract(package)?, Vec::new(), Layout::Detail)
        }
        ContractsCommand::Revisions { package, list } => listing(
            &format!("{}/revisions", contract(package)?),
            list.limit,
            Layout::Rows(REVISIONS),
        ),
        ContractsCommand::Diff {
            package,
            revision,
            against,
        } => single(
            Method::Get,
            format!("{}/revisions/{revision}/diff", contract(package)?),
            vec![("against", against.to_string())],
            Layout::Detail,
        ),
        ContractsCommand::Delete { package } => single(
            Method::Delete,
            contract(package)?,
            Vec::new(),
            Layout::Detail,
        ),
    })
}

#[cfg(test)]
#[path = "plan_test.rs"]
mod plan_test;
