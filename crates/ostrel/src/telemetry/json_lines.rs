//! The JSON log format: one line per event, written by a layer that knows what a call adds to a line.

use std::io::Write as _;
use std::sync::{Arc, PoisonError, RwLock};

use ostrel_auth::untrusted::MAX_SHOWN_CHARACTERS;
use ostrel_config::LogsConfig;
use ostrel_core::call_log::{
    FIELDS, REDACTED, SPAN_NAME, TENANT, USER_ATTRIBUTES, is_never_logged,
};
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

/// What a line shows where it left out the rest of a value.
const CUT_MARK: &str = "…";

/// The most entries of a list attribute of a user that a line shows.
const MAX_LOGGED_LIST_ENTRIES: usize = 16;

/// The field the `tracing` macros give an event's message.
const MESSAGE: &str = "message";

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
                    if name == USER_ATTRIBUTES {
                        put_user_attributes(&mut line, value);
                    } else if name != TENANT || named.include_tenant {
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

/// Writes each attribute of the user a call span holds as `user.<name>`.
fn put_user_attributes(line: &mut Map<String, Value>, held: &Value) {
    let Some(Ok(Value::Object(attributes))) = held.as_str().map(serde_json::from_str::<Value>)
    else {
        return;
    };
    for (name, value) in attributes {
        let shown = if is_never_logged(&name) {
            Value::from(REDACTED)
        } else {
            cut(value)
        };
        line.insert(format!("user.{name}"), shown);
    }
}

/// A value of the user as a line shows it: a text cut to the length of a value a token chose, a list cut in the
/// length of its entries and in their number, with a mark where something was left out.
fn cut(value: Value) -> Value {
    match value {
        Value::String(text) => Value::String(cut_text(&text)),
        Value::Array(entries) => {
            let left_out = entries.len() > MAX_LOGGED_LIST_ENTRIES;
            let mut shown: Vec<Value> = entries
                .into_iter()
                .take(MAX_LOGGED_LIST_ENTRIES)
                .map(cut)
                .collect();
            if left_out {
                shown.push(Value::from(CUT_MARK));
            }
            Value::Array(shown)
        }
        other @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_)) => other,
    }
}

fn cut_text(text: &str) -> String {
    let mut characters = text.chars();
    let mut shown: String = characters.by_ref().take(MAX_SHOWN_CHARACTERS).collect();
    if characters.next().is_some() {
        shown.push_str(CUT_MARK);
    }
    shown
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
