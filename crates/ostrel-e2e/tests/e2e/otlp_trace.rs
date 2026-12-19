//! What the scenarios about traces share: a tracer provider for the SDK that exports to the collector a test owns,
//! an SDK Responder inside the test process, and the spans a collector received read as plain values.

use std::error::Error;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use opentelemetry::trace::{
    SpanContext, SpanId, TraceContextExt as _, TraceFlags, TraceId, TraceState, Tracer as _,
    TracerProvider as _,
};
use opentelemetry::{Context, global};
use opentelemetry_otlp::{SpanExporter as OtlpExporter, WithExportConfig as _};
use opentelemetry_proto::tonic::common::v1::any_value::Value as Wire;
use opentelemetry_sdk::error::{OTelSdkError, OTelSdkResult};
use opentelemetry_sdk::trace::{SdkTracerProvider, SpanData, SpanExporter};
use ostrel_contract_fixtures::example_contract::{Orders, OrdersHandler};
use ostrel_e2e::gates::Gates;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Warehouse;
use ostrel_sdk::Client;
use ostrel_testkit::collector::Collector;
use prost::Message as _;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

pub(crate) const INTERNAL: i32 = 1;
pub(crate) const SERVER: i32 = 2;
pub(crate) const CLIENT: i32 = 3;
pub(crate) const PRODUCER: i32 = 4;
pub(crate) const CONSUMER: i32 = 5;

/// Hands a batch to a task that sends it, so that ending a span never waits for the network: the simple processor
/// of the provider exports on the thread that ends the span.
#[derive(Debug)]
struct Forwarding(mpsc::UnboundedSender<Vec<SpanData>>);

impl SpanExporter for Forwarding {
    fn export(&self, batch: Vec<SpanData>) -> impl Future<Output = OTelSdkResult> + Send {
        std::future::ready(
            self.0
                .send(batch)
                .map_err(|_closed| OTelSdkError::AlreadyShutdown),
        )
    }
}

/// The tracer provider the SDK of this process reads.
///
/// The SDK reads the process-wide provider and nothing else, so installing one is visible to every test of the
/// process. Every test of this suite runs in a process of its own (nextest), which is what keeps a provider a
/// test installs from being seen by another; no test that installs one may run beside another in one process.
pub(crate) struct SdkTracing {
    provider: SdkTracerProvider,
    sending: JoinHandle<()>,
}

impl Drop for SdkTracing {
    fn drop(&mut self) {
        self.sending.abort();
    }
}

impl SdkTracing {
    pub(crate) fn exporting_to(collector: &Collector) -> Result<Self, Box<dyn Error>> {
        let exporter = OtlpExporter::builder()
            .with_tonic()
            .with_endpoint(collector.endpoint())
            .build()?;
        let (sender, mut batches) = mpsc::unbounded_channel();
        let sending = tokio::spawn(async move {
            while let Some(batch) = batches.recv().await {
                if exporter.export(batch).await.is_err() {
                    return;
                }
            }
        });
        let provider = SdkTracerProvider::builder()
            .with_simple_exporter(Forwarding(sender))
            .build();
        global::set_tracer_provider(provider.clone());
        Ok(Self { provider, sending })
    }

    /// The context of a caller that is inside a span of its own, in the trace `trace` that an upstream span
    /// named `upstream` started and sampled.
    pub(crate) fn caller_in(&self, trace: &str, upstream: &str) -> Result<Context, Box<dyn Error>> {
        let tracer = self.provider.tracer("m6-acceptance");
        let origin = remote_context(trace, upstream, TraceFlags::SAMPLED)?;
        let span = tracer.start_with_context("m6.caller", &origin);
        Ok(Context::new().with_span(span))
    }
}

fn remote_context(trace: &str, span: &str, flags: TraceFlags) -> Result<Context, Box<dyn Error>> {
    Ok(Context::new().with_remote_span_context(SpanContext::new(
        TraceId::from_hex(trace)?,
        SpanId::from_hex(span)?,
        flags,
        true,
        TraceState::default(),
    )))
}

/// The context of a caller whose trace is not sampled.
pub(crate) fn unsampled_caller_in(trace: &str, span: &str) -> Result<Context, Box<dyn Error>> {
    remote_context(trace, span, TraceFlags::default())
}

/// An SDK Responder of `Orders/Create`, which runs in this process until it is stopped.
pub(crate) struct Responding {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl Responding {
    /// Serves in `group` through `client` and answers once the registration is accepted.
    pub(crate) async fn start(client: &Client, group: &str) -> Result<Self, Box<dyn Error>> {
        let warehouse = Warehouse {
            group: group.to_owned(),
            gates: Gates::default(),
            report: Arc::new(|_event, _order_id| {}),
        };
        let mut serving = client
            .serve(OrdersHandler::handlers(warehouse)?)
            .only(&[Orders::CREATE])
            .group(group)
            .capacity(2)
            .drain_timeout(Duration::from_secs(3));
        let ready = serving.ready();
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(async move {
            drop(
                serving
                    .run_until(async move {
                        drop(stopped.await);
                    })
                    .await,
            );
        });
        bounded("the responder being registered", GRACE, ready.wait()).await??;
        Ok(Self { stop, task })
    }

    /// Drains the Responder and answers once it has left: its Session is closed and nothing is served by it.
    pub(crate) async fn stop(self) -> Result<(), Box<dyn Error>> {
        self.stop
            .send(())
            .map_err(|_gone| "the responder had already stopped")?;
        bounded("the responder draining", GRACE, self.task).await??;
        Ok(())
    }
}

/// A span a collector received.
#[derive(Debug, Clone)]
pub(crate) struct Exported {
    pub(crate) name: String,
    pub(crate) kind: i32,
    pub(crate) trace: Vec<u8>,
    pub(crate) id: Vec<u8>,
    pub(crate) parent: Vec<u8>,
    pub(crate) start: u64,
    pub(crate) end: u64,
    pub(crate) attributes: Vec<(String, String)>,
    pub(crate) events: Vec<String>,
    pub(crate) links: usize,
    /// `service.instance.id` of the exporter that sent it, where it names one.
    pub(crate) instance: Option<String>,
    /// The span as it was received, every byte of it.
    pub(crate) bytes: Vec<u8>,
}

impl Exported {
    pub(crate) fn attribute(&self, key: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(name, _value)| name == key)
            .map(|(_name, value)| value.as_str())
    }
}

fn shown(value: Option<&Wire>) -> String {
    match value {
        Some(Wire::StringValue(text)) => text.clone(),
        Some(Wire::IntValue(number)) => number.to_string(),
        Some(Wire::BoolValue(flag)) => flag.to_string(),
        other => format!("{other:?}"),
    }
}

/// Every span the collector received, in the order of arrival.
pub(crate) fn exported(collector: &Collector) -> Vec<Exported> {
    collector
        .received()
        .into_iter()
        .flat_map(|received| {
            let instance = received.resource.iter().find_map(|attribute| {
                attribute
                    .strip_prefix("service.instance.id=")
                    .map(str::to_owned)
            });
            received
                .spans
                .into_iter()
                .map(|span| Exported {
                    name: span.name.clone(),
                    kind: span.kind,
                    trace: span.trace_id.clone(),
                    id: span.span_id.clone(),
                    parent: span.parent_span_id.clone(),
                    start: span.start_time_unix_nano,
                    end: span.end_time_unix_nano,
                    attributes: span
                        .attributes
                        .iter()
                        .map(|pair| {
                            (
                                pair.key.clone(),
                                shown(pair.value.as_ref().and_then(|value| value.value.as_ref())),
                            )
                        })
                        .collect(),
                    events: span.events.iter().map(|event| event.name.clone()).collect(),
                    links: span.links.len(),
                    instance: instance.clone(),
                    bytes: span.encode_to_vec(),
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Waits until `enough` holds of the spans the collector received, and answers them.
pub(crate) async fn until_exported(
    what: &'static str,
    collector: &Collector,
    enough: impl Fn(&[Exported]) -> bool,
) -> Result<Vec<Exported>, Box<dyn Error>> {
    until(what, Duration::from_secs(60), || async {
        let spans = exported(collector);
        enough(&spans).then_some(spans)
    })
    .await
    .map_err(|stalled| {
        let seen: Vec<String> = exported(collector)
            .iter()
            .map(|span| {
                format!(
                    "{} kind {} trace {}",
                    span.name,
                    span.kind,
                    hex(&span.trace)
                )
            })
            .collect();
        format!("{stalled}; the collector had {seen:#?}").into()
    })
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .concat()
}
