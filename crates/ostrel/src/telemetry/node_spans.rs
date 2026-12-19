//! The spans of a node: where the node's spans go, and what the node does about them, as `observability.otlp`
//! says. A node with no endpoint has no exporter: its spans are dropped, it samples nothing it starts and it
//! reads no record of a call to describe one that ended.

use std::sync::Arc;
use std::time::Duration;

use opentelemetry_sdk::trace::SpanExporter;
use tokio::time::Instant;

use ostrel_config::{ObservabilityConfig, SecretResolutionError, SecretSource};
use ostrel_core::spans::{
    DroppedSpans, EndedSpans, PendingEnds, SampleRatio, SampleRatioError, SpanDetail, SpanSink,
};
use ostrel_gateway_proto::identifiers::NodeId;

use super::otlp::{OtlpSetupError, span_exporter};
use super::span_export::{ExportLimits, Flushed, SpanExport, node_resource};

#[derive(Debug, thiserror::Error)]
pub enum NodeSpansError {
    #[error("observability.otlp.headers cannot be read: {0}")]
    HeadersUnreadable(SecretResolutionError),
    #[error("observability.otlp.headers is not UTF-8")]
    HeadersNotText,
    #[error("observability.otlp.sample_ratio: {0}")]
    SampleRatio(#[from] SampleRatioError),
    #[error(transparent)]
    Exporter(#[from] OtlpSetupError),
}

pub struct NodeSpans {
    sink: Arc<dyn SpanSink>,
    export: Option<SpanExport>,
    sampling: SampleRatio,
    pending: PendingEnds,
}

/// Starts what `observability` asks for.
pub fn start(
    observability: &ObservabilityConfig,
    node_id: NodeId,
    secrets: &SecretSource<'_>,
) -> Result<NodeSpans, NodeSpansError> {
    let Some(otlp) = &observability.otlp else {
        return Ok(NodeSpans::none());
    };
    let headers = otlp
        .headers
        .as_ref()
        .map(|reference| reference.resolve(secrets))
        .transpose()
        .map_err(NodeSpansError::HeadersUnreadable)?;
    let headers = headers
        .as_ref()
        .map(|headers| {
            headers
                .expose_str()
                .map_err(|_not_utf8| NodeSpansError::HeadersNotText)
        })
        .transpose()?;
    let sampling = SampleRatio::try_from(otlp.sample_ratio)?;
    let exporter = span_exporter(otlp, headers)?;
    Ok(NodeSpans::exporting(exporter, node_id, sampling))
}

/// How long a draining node waits for its collector to take the spans still queued.
pub const DRAIN_FLUSH_SLICE: Duration = Duration::from_secs(5);

impl NodeSpans {
    /// A node that exports nothing.
    pub fn none() -> Self {
        Self {
            sink: Arc::new(DroppedSpans),
            export: None,
            sampling: SampleRatio::NEVER,
            pending: PendingEnds::new(0),
        }
    }

    /// A node whose sampled spans go to `exporter`, and which starts traces at `sampling`.
    pub fn exporting<E: SpanExporter + 'static>(
        exporter: E,
        node_id: NodeId,
        sampling: SampleRatio,
    ) -> Self {
        let limits = ExportLimits::default();
        let export = SpanExport::start(exporter, &node_resource(node_id), limits);
        Self {
            pending: PendingEnds::new(limits.queue),
            sink: export.sink(),
            sampling,
            export: Some(export),
        }
    }

    pub fn sink(&self) -> Arc<dyn SpanSink> {
        Arc::clone(&self.sink)
    }

    pub fn sampling(&self) -> SampleRatio {
        self.sampling
    }

    /// What the spans of this node show beyond the fixed attributes: the user attributes `listed` are kept with
    /// a call and shown only by a node that exports.
    pub fn detail(&self, include_tenant: bool, listed: &[String]) -> SpanDetail {
        SpanDetail {
            include_tenant,
            user_attributes: if self.export.is_some() {
                listed.to_vec()
            } else {
                Vec::new()
            },
        }
    }

    /// What describes the spans of the calls and attempts a transition ended, for a node that exports; a node
    /// that does not has none, so that it never reads the record of a call that ended.
    pub fn ended(&self, detail: SpanDetail) -> Option<EndedSpans> {
        self.export
            .as_ref()
            .map(|_export| EndedSpans::new(Arc::clone(&self.sink), detail, self.pending.clone()))
    }

    /// How many sampled spans were queued and are not yet exported.
    pub fn unexported(&self) -> u64 {
        self.export.as_ref().map_or(0, SpanExport::unexported)
    }

    /// Describes the ends still being described and then exports what is queued, for at most
    /// [`DRAIN_FLUSH_SLICE`] in all and not past `ends_by`, when the shutdown ends.
    pub async fn flush_by(&self, ends_by: Instant) -> Flushed {
        let left = ends_by.saturating_duration_since(Instant::now());
        self.flush(DRAIN_FLUSH_SLICE.min(left)).await
    }

    /// Describes the ends still being described, for at most half of `slice`, and then exports what is queued with
    /// what is left of it, whatever the descriptions did; a description still running then is lost and counted.
    pub(crate) async fn flush(&self, slice: Duration) -> Flushed {
        let Some(export) = &self.export else {
            return Flushed::Done;
        };
        let started = Instant::now();
        let ends_by = started + slice;
        let reads_end_by = started + slice / 2;
        let reads_abandoned = tokio::time::timeout_at(reads_end_by, self.pending.idle())
            .await
            .is_err();
        if reads_abandoned {
            for _held in 0..self.pending.abandon() {
                self.sink.lost();
            }
        }
        let exported = export
            .flush(ends_by.saturating_duration_since(Instant::now()))
            .await;
        if reads_abandoned && exported == Flushed::Done {
            Flushed::TimedOut
        } else {
            exported
        }
    }
}

#[cfg(test)]
#[path = "node_spans_test.rs"]
mod node_spans_test;
