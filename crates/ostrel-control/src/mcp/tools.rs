//! The tools an MCP client is offered: each is one route of the Admin API, with the role the route declares.
//!
//! No tool reads a payload or pushes a contract, since no tool is built on `/payload` or on `contracts:push`.

use axum::http::Method;
use ostrel_auth::control::ControlRole;
use serde_json::{Map, Value, json};

use crate::percent::encode;

/// The name of the one tool that writes.
pub(super) const CANCEL_CALL: &str = "cancel_call";

/// What a tool asks of the Admin API.
#[derive(Debug, PartialEq)]
pub(super) struct Plan {
    pub(super) method: Method,
    pub(super) target: String,
    pub(super) body: Option<Value>,
}

/// The arguments of a tool call.
pub(super) type Args = Map<String, Value>;

#[derive(Clone, Copy)]
enum Kind {
    Text,
    Count,
}

struct Param {
    name: &'static str,
    description: &'static str,
    kind: Kind,
    required: bool,
}

const fn text(name: &'static str, description: &'static str) -> Param {
    Param {
        name,
        description,
        kind: Kind::Text,
        required: false,
    }
}

const fn needed(name: &'static str, description: &'static str) -> Param {
    Param {
        name,
        description,
        kind: Kind::Text,
        required: true,
    }
}

const fn count(name: &'static str, description: &'static str) -> Param {
    Param {
        name,
        description,
        kind: Kind::Count,
        required: false,
    }
}

const LIMIT: Param = count(
    "limit",
    "How many items to answer, 1 to 500; 50 when absent.",
);
const CURSOR: Param = text(
    "cursor",
    "The `next` of the previous answer, to read the page after it; absent for the first page.",
);

/// A tool: what it is called, what it says of itself, who may use it and how it is asked of the Admin API.
pub(super) struct Tool {
    pub(super) name: &'static str,
    description: &'static str,
    pub(super) role: ControlRole,
    params: &'static [Param],
    plan: fn(&Args) -> Result<Plan, String>,
}

impl Tool {
    /// The JSON Schema of the arguments the tool takes.
    pub(super) fn input_schema(&self) -> Map<String, Value> {
        let mut properties = Map::new();
        let mut required = Vec::new();
        for param in self.params {
            let kind = match param.kind {
                Kind::Text => json!({"type": "string", "description": param.description}),
                Kind::Count => {
                    json!({"type": "integer", "minimum": 1, "description": param.description})
                }
            };
            properties.insert(param.name.to_owned(), kind);
            if param.required {
                required.push(json!(param.name));
            }
        }
        let mut schema = Map::new();
        schema.insert("type".to_owned(), json!("object"));
        schema.insert("properties".to_owned(), Value::Object(properties));
        if !required.is_empty() {
            schema.insert("required".to_owned(), Value::Array(required));
        }
        schema.insert("additionalProperties".to_owned(), json!(false));
        schema
    }

    pub(super) fn description(&self) -> String {
        format!(
            "{} Needs the `{}` role.{}",
            self.description,
            self.role,
            if self.name == CANCEL_CALL {
                ""
            } else {
                " Read-only."
            }
        )
    }

    /// What the Admin API is asked for the arguments given, or what is wrong with them.
    pub(super) fn plan(&self, args: &Args) -> Result<Plan, String> {
        for name in args.keys() {
            if !self.params.iter().any(|param| param.name == name) {
                return Err(format!(
                    "`{}` takes no argument `{}`",
                    self.name,
                    clip(name)
                ));
            }
        }
        for param in self.params {
            match args.get(param.name) {
                None if param.required => {
                    return Err(format!(
                        "`{}` needs the argument `{}`",
                        self.name, param.name
                    ));
                }
                None => {}
                Some(Value::String(value)) if matches!(param.kind, Kind::Text) => {
                    if value.is_empty() {
                        return Err(format!("the argument `{}` is empty", param.name));
                    }
                }
                Some(Value::Number(value)) if matches!(param.kind, Kind::Count) => {
                    if value.as_u64().is_none() {
                        return Err(format!("the argument `{}` is not a count", param.name));
                    }
                }
                Some(_other) => {
                    return Err(format!(
                        "the argument `{}` is not {}",
                        param.name,
                        match param.kind {
                            Kind::Text => "text",
                            Kind::Count => "a whole number",
                        }
                    ));
                }
            }
        }
        (self.plan)(args)
    }
}

/// `text` cut to at most 128 bytes with a marker where it was cut: what a client names is never carried whole into
/// a record of the audit log or an answer.
pub(super) fn clip(text: &str) -> String {
    const LIMIT: usize = 128;
    if text.len() <= LIMIT {
        return text.to_owned();
    }
    let end = (0..=LIMIT)
        .rev()
        .find(|at| text.is_char_boundary(*at))
        .unwrap_or(0);
    format!("{}…(truncated)", text.get(..end).unwrap_or(""))
}

fn arg<'a>(args: &'a Args, name: &str) -> Option<&'a str> {
    args.get(name).and_then(Value::as_str)
}

fn count_of(args: &Args, name: &str) -> Option<u64> {
    args.get(name).and_then(Value::as_u64)
}

/// `path` with the query the arguments named make.
fn read(path: &str, args: &Args, names: &[&str]) -> Plan {
    let mut pairs = Vec::new();
    for name in names {
        if let Some(value) = arg(args, name) {
            pairs.push(format!("{name}={}", encode(value)));
        } else if let Some(value) = count_of(args, name) {
            pairs.push(format!("{name}={value}"));
        }
    }
    let target = if pairs.is_empty() {
        path.to_owned()
    } else {
        format!("{path}?{}", pairs.join("&"))
    };
    Plan {
        method: Method::GET,
        target,
        body: None,
    }
}

fn needs<'a>(args: &'a Args, name: &str) -> Result<&'a str, String> {
    arg(args, name).ok_or_else(|| format!("the argument `{name}` is missing"))
}

/// The tools, in the order a client lists them.
pub(super) const TOOLS: &[Tool] = &[
    Tool {
        name: "list_contracts",
        description: "Lists the contracts the cluster serves, one item per package: `package`, `latestRevision`, `opsCount`, `deprecated`. Page with `cursor`.",
        role: ControlRole::Viewer,
        params: &[LIMIT, CURSOR],
        plan: |args| Ok(read("/api/v1/contracts", args, &["limit", "cursor"])),
    },
    Tool {
        name: "get_contract",
        description: "The latest revision of one contract: its `ops`, its `revision` and `hash`, and the `.proto` text rendered from its descriptors in `proto`.",
        role: ControlRole::Viewer,
        params: &[needed(
            "package",
            "The proto package, for example `acme.billing.v1`.",
        )],
        plan: |args| {
            Ok(Plan {
                method: Method::GET,
                target: format!("/api/v1/contracts/{}", encode(needs(args, "package")?)),
                body: None,
            })
        },
    },
    Tool {
        name: "diff_revisions",
        description: "What differs between two revisions of a contract, and which of the differences break callers: `changes` and `breaking`. The breaking changes run from `from` to `to`.",
        role: ControlRole::Viewer,
        params: &[
            needed("package", "The proto package."),
            needed(
                "from",
                "The older revision number, from `get_contract` or the revisions of the package.",
            ),
            needed("to", "The newer revision number."),
        ],
        plan: |args| {
            Ok(Plan {
                method: Method::GET,
                target: format!(
                    "/api/v1/contracts/{}/revisions/{}/diff?against={}",
                    encode(needs(args, "package")?),
                    encode(needs(args, "to")?),
                    encode(needs(args, "from")?)
                ),
                body: None,
            })
        },
    },
    Tool {
        name: "check_contract",
        description: "Checks a contract as a push would, and changes nothing: whether it compiles, what differs from the latest revision, which changes break callers and whether the caller owns the package. `descriptor_set` is the base64 of a binary `FileDescriptorSet`.",
        role: ControlRole::Viewer,
        params: &[
            needed("package", "The proto package the descriptor set declares."),
            needed(
                "descriptor_set",
                "The base64 of the binary FileDescriptorSet.",
            ),
        ],
        plan: |args| {
            Ok(Plan {
                method: Method::POST,
                target: "/api/v1/contracts:check".to_owned(),
                body: Some(json!({
                    "package": needs(args, "package")?,
                    "descriptor_set": needs(args, "descriptor_set")?,
                })),
            })
        },
    },
    Tool {
        name: "list_ops",
        description: "Lists every op: `op`, `pattern`, `dispatch`, `delivery`, `valid` (false when the op is held back, with its reasons) and a summary of its live groups.",
        role: ControlRole::Viewer,
        params: &[LIMIT, CURSOR],
        plan: |args| Ok(read("/api/v1/ops", args, &["limit", "cursor"])),
    },
    Tool {
        name: "get_op_policy",
        description: "The effective policy of one op, each field with the layer it comes from (`source`), whether the op is valid, which Listeners expose it and its live groups and registrations.",
        role: ControlRole::Viewer,
        params: &[needed(
            "op",
            "The op id, for example `acme.billing.v1.Invoices/Issue`.",
        )],
        plan: |args| {
            Ok(Plan {
                method: Method::GET,
                target: format!("/api/v1/ops/{}", encode(needs(args, "op")?)),
                body: None,
            })
        },
    },
    Tool {
        name: "list_registrations",
        description: "Lists the live registrations of Responders: `regId`, `clientId`, `group`, `node`, `ops`, the `leaseExpiresUnixUs` of the lease and the free credits. Times are microseconds since the Unix epoch.",
        role: ControlRole::Viewer,
        params: &[
            text("op", "Only registrations of this op."),
            text("group", "Only registrations of this group."),
            text("node", "Only registrations held through this node."),
            LIMIT,
            CURSOR,
        ],
        plan: |args| {
            Ok(read(
                "/api/v1/registrations",
                args,
                &["op", "group", "node", "limit", "cursor"],
            ))
        },
    },
    Tool {
        name: "list_calls",
        description: "Lists calls, newest first: `callId`, `op`, `state` (ADMITTED, WAITING, QUEUED, RUNNING, BACKOFF, COMPLETED), `outcome` once it ended, `clientId`, `tenant` and times in microseconds since the Unix epoch. Never a payload.",
        role: ControlRole::Viewer,
        params: &[
            text("op", "Only calls of this op."),
            text(
                "state",
                "A state, or NON_TERMINAL for the calls in progress.",
            ),
            text("tenant", "Only calls of this tenant."),
            text("client_id", "Only calls made by this Client."),
            text(
                "since",
                "Only calls newer than this many microseconds before now.",
            ),
            LIMIT,
            CURSOR,
        ],
        plan: |args| {
            Ok(read(
                "/api/v1/calls",
                args,
                &[
                    "op",
                    "state",
                    "tenant",
                    "client_id",
                    "since",
                    "limit",
                    "cursor",
                ],
            ))
        },
    },
    Tool {
        name: "get_call",
        description: "The whole record of a call except its payloads: its `attempts` timeline, its `branches` when it is a Broadcast, its `progress`, its `outcome` and, for a streaming call, the state of its channels in `stream`.",
        role: ControlRole::Viewer,
        params: &[needed("call_id", "The call id, as `list_calls` gives it.")],
        plan: |args| {
            Ok(Plan {
                method: Method::GET,
                target: format!("/api/v1/calls/{}", encode(needs(args, "call_id")?)),
                body: None,
            })
        },
    },
    Tool {
        name: "get_dedup_record",
        description: "The deduplication record of an idempotency key: the call it is bound to and until when.",
        role: ControlRole::Operator,
        params: &[
            needed("op", "The op the key belongs to."),
            needed(
                "scope",
                "The scope the key was made in: the Client's id or the tenant, as the op's rule says.",
            ),
            needed("key", "The idempotency key."),
        ],
        plan: |args| Ok(read("/api/v1/dedup", args, &["op", "scope", "key"])),
    },
    Tool {
        name: "list_nodes",
        description: "Lists the nodes of the cluster: `nodeId`, `version`, `health`, `connections`, `sessions`, and the instant the list was read in `atUnixUs`.",
        role: ControlRole::Viewer,
        params: &[LIMIT, CURSOR],
        plan: |args| Ok(read("/api/v1/nodes", args, &["limit", "cursor"])),
    },
    Tool {
        name: "get_config",
        description: "The canonical configuration of the node answering, with every secret redacted.",
        role: ControlRole::Admin,
        params: &[],
        plan: |args| Ok(read("/api/v1/config", args, &[])),
    },
    Tool {
        name: "list_audit",
        description: "Lists audit events, newest first: `action`, `actor` (`surface`, `subject`, `clientId`, `ip`), `target`, `details`, `outcome`, `atUnixUs` and `traceId`.",
        role: ControlRole::Admin,
        params: &[
            text(
                "action",
                "Only events of this action, for example `call.cancelled`.",
            ),
            text(
                "since",
                "Only events newer than this many microseconds before now.",
            ),
            LIMIT,
            CURSOR,
        ],
        plan: |args| {
            Ok(read(
                "/api/v1/audit",
                args,
                &["action", "since", "limit", "cursor"],
            ))
        },
    },
];

/// The one write, offered only where `control.mcp.allow_writes` is true.
pub(super) const WRITE_TOOLS: &[Tool] = &[Tool {
    name: CANCEL_CALL,
    description: "Cancels one call. Changes the cluster: an attempt that is running is asked to stop. Answers the state the call is left in and `made`, false when the call had already ended or was already stopping.",
    role: ControlRole::Operator,
    params: &[
        needed("call_id", "The call id, as `list_calls` gives it."),
        needed(
            "reason",
            "Why the call is cancelled, at most 256 characters; it is kept in the audit log.",
        ),
    ],
    plan: |args| {
        Ok(Plan {
            method: Method::POST,
            target: format!("/api/v1/calls/{}:cancel", encode(needs(args, "call_id")?)),
            body: Some(json!({"reason": needs(args, "reason")?})),
        })
    },
}];

#[cfg(test)]
#[path = "tools_test.rs"]
mod tools_test;
