//! The JSON log format: one line per event, written by a layer that knows what a call adds to a line.

use std::io::Write as _;
use std::sync::{Arc, PoisonError, RwLock};

use ostrel_config::LogsConfig;
use ostrel_core::call_log::{FIELDS, SPAN_NAME, TENANT};
use ostrel_proto::identifiers::NodeId;
use serde_json::{Map, Value};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::time::{FormatTime as _, SystemTime};
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::{LookupSpan, Scope};

/// The fields of a line that the logger writes itself, and that no event or span can set.
const TS: &str = "ts";
const LEVEL: &str = "level";
const TARGET: &str = "target";
const MSG: &str = "msg";
const NODE_ID: &str = "node_id";
const RESERVED: [&str; 5] = [TS, LEVEL, TARGET, MSG, NODE_ID];

/// The field the `tracing` macros give an event's message.
const MESSAGE: &str = "message";

/// The words a field name ends in when its value is never logged: a payload, or what authenticates.
/// A name matches whole, or as its last `_`-separated words, so that `client_secret` is redacted and
/// `payload_bytes` or `idempotency_key` is not.
const NEVER_LOGGED: [&str; 9] = [
    "payload",
    "token",
    "secret",
    "password",
    "authorization",
    "bearer",
    "credentials",
    "api_key",
    "private_key",
];

fn is_never_logged(name: &str) -> bool {
    NEVER_LOGGED.iter().any(|word| {
        name.strip_suffix(word)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('_'))
    })
}

const REDACTED: &str = "[redacted]";

/// What the node told the logger after it was installed, because the logger is installed before the config
/// is read and before the node has a name.
#[derive(Debug)]
struct Named {
    node_id: Option<String>,
    include_tenant: bool,
}

impl Default for Named {
    fn default() -> Self {
        Self {
            node_id: None,
            include_tenant: true,
        }
    }
}

/// Where a node tells the installed logger its name and what to leave out of a line. It is a layer of the
/// logger that does nothing, so that the dispatcher can find it again.
#[derive(Debug, Clone, Default)]
pub(super) struct Naming(Arc<RwLock<Named>>);

impl Naming {
    pub(super) fn announce(&self, node_id: NodeId, logs: &LogsConfig) {
        let mut named = self.0.write().unwrap_or_else(PoisonError::into_inner);
        named.node_id = Some(node_id.to_string());
        named.include_tenant = logs.include_tenant;
    }
}

impl<S: Subscriber> Layer<S> for Naming {}

/// The fields a call span recorded, which the lines logged inside it carry.
struct CallFields(Map<String, Value>);

/// Writes every event as a JSON line.
pub(super) struct JsonLines<W> {
    writer: W,
    naming: Naming,
}

impl<W> JsonLines<W> {
    pub(super) fn new(writer: W, naming: Naming) -> Self {
        Self { writer, naming }
    }
}

/// Where the fields being read come from, which decides what is kept of them.
#[derive(Clone, Copy)]
enum Origin {
    CallSpan,
    Event,
}

struct Fields<'a> {
    into: &'a mut Map<String, Value>,
    origin: Origin,
}

impl Fields<'_> {
    fn put(&mut self, field: &Field, value: Value) {
        let name = field.name();
        match self.origin {
            Origin::CallSpan => {
                if FIELDS.contains(&name) {
                    self.into.insert(name.to_owned(), value);
                }
            }
            Origin::Event if name == MESSAGE => {
                self.into.insert(MSG.to_owned(), value);
            }
            Origin::Event if RESERVED.contains(&name) => {}
            Origin::Event if is_never_logged(name) => {
                self.into.insert(name.to_owned(), Value::from(REDACTED));
            }
            Origin::Event => {
                self.into.insert(name.to_owned(), value);
            }
        }
    }
}

impl Visit for Fields<'_> {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.put(field, Value::from(value));
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.put(field, Value::from(value));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.put(field, Value::from(value));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.put(field, Value::from(value));
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.put(field, Value::from(format!("{value:?}")));
    }
}

impl<S, W> Layer<S> for JsonLines<W>
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    W: for<'writer> MakeWriter<'writer> + 'static,
{
    fn on_new_span(&self, attributes: &Attributes<'_>, id: &Id, context: Context<'_, S>) {
        if attributes.metadata().name() != SPAN_NAME {
            return;
        }
        if let Some(span) = context.span(id) {
            let mut fields = Map::new();
            attributes.record(&mut Fields {
                into: &mut fields,
                origin: Origin::CallSpan,
            });
            span.extensions_mut().insert(CallFields(fields));
        }
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, context: Context<'_, S>) {
        if let Some(span) = context.span(id)
            && let Some(CallFields(fields)) = span.extensions_mut().get_mut::<CallFields>()
        {
            values.record(&mut Fields {
                into: fields,
                origin: Origin::CallSpan,
            });
        }
    }

    fn on_event(&self, event: &Event<'_>, context: Context<'_, S>) {
        let named = self.naming.0.read().unwrap_or_else(PoisonError::into_inner);
        let mut line = Map::new();
        for span in context
            .event_scope(event)
            .into_iter()
            .flat_map(Scope::from_root)
        {
            if let Some(CallFields(fields)) = span.extensions().get::<CallFields>() {
                for (name, value) in fields {
                    if name != TENANT || named.include_tenant {
                        line.insert(name.clone(), value.clone());
                    }
                }
            }
        }
        event.record(&mut Fields {
            into: &mut line,
            origin: Origin::Event,
        });
        let metadata = event.metadata();
        line.insert(TS.to_owned(), Value::from(now()));
        line.insert(LEVEL.to_owned(), Value::from(metadata.level().as_str()));
        line.insert(TARGET.to_owned(), Value::from(metadata.target()));
        line.entry(MSG)
            .or_insert_with(|| Value::from(String::new()));
        if let Some(node_id) = &named.node_id {
            line.insert(NODE_ID.to_owned(), Value::from(node_id.as_str()));
        }
        drop(named);

        let mut text = Value::Object(line).to_string();
        text.push('\n');
        let mut writer = self.writer.make_writer();
        // A logger has nowhere to report that it cannot write.
        writer.write_all(text.as_bytes()).unwrap_or_default();
    }
}

fn now() -> String {
    let mut instant = String::new();
    SystemTime
        .format_time(&mut Writer::new(&mut instant))
        .unwrap_or_default();
    instant
}

#[cfg(test)]
#[path = "json_lines_test.rs"]
mod json_lines_test;
