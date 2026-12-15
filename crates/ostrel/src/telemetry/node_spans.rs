//! The spans of a node: where the node's spans go, and what the node does about them, as `observability.otlp`
//! says. A node with no endpoint has no exporter: its spans are dropped, it samples nothing it starts and it
//! reads no record of a call to describe one that ended.

use std::sync::Arc;
use std::time::Duration;

use ostrel_config::{ObservabilityConfig, SecretResolutionError, SecretSource};
use ostrel_core::spans::{DroppedSpans, EndedSpans, SampleRatio, SpanDetail, SpanSink};
use ostrel_proto::identifiers::NodeId;

use super::otlp::{OtlpSetupError, span_exporter};
use super::span_export::{ExportLimits, Flushed, SpanExport, node_resource};

#[derive(Debug, thiserror::Error)]
pub enum NodeSpansError {
    #[error("observability.otlp.headers cannot be read: {0}")]
    HeadersUnreadable(SecretResolutionError),
    #[error("observability.otlp.headers is not UTF-8")]
    HeadersNotText,
    #[error(transparent)]
    Exporter(#[from] OtlpSetupError),
}

pub struct NodeSpans {
    sink: Arc<dyn SpanSink>,
    export: Option<SpanExport>,
    sampling: SampleRatio,
}

/// Starts what `observability` asks for.
pub fn start(
    observability: &ObservabilityConfig,
    node_id: NodeId,
    secrets: &SecretSource<'_>,
) -> Result<NodeSpans, NodeSpansError> {
    let Some(otlp) = &observability.otlp else {
        return Ok(NodeSpans {
            sink: Arc::new(DroppedSpans),
            export: None,
            sampling: SampleRatio::NEVER,
        });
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
    let exporter = span_exporter(otlp, headers)?;
    let export = SpanExport::start(exporter, &node_resource(node_id), ExportLimits::default());
    Ok(NodeSpans {
        sink: export.sink(),
        sampling: SampleRatio::try_from(otlp.sample_ratio).unwrap_or(SampleRatio::NEVER),
        export: Some(export),
    })
}

impl NodeSpans {
    pub fn sink(&self) -> Arc<dyn SpanSink> {
        Arc::clone(&self.sink)
    }

    pub fn sampling(&self) -> SampleRatio {
        self.sampling
    }

    /// What describes the spans of the calls and attempts a transition ended, for a node that exports; a node
    /// that does not has none, so that it never reads the record of a call that ended.
    pub fn ended(&self, detail: SpanDetail) -> Option<EndedSpans> {
        self.export
            .as_ref()
            .map(|_export| EndedSpans::new(Arc::clone(&self.sink), detail))
    }

    /// Exports what is queued, for at most `slice`.
    pub async fn flush(&self, slice: Duration) -> Flushed {
        match &self.export {
            Some(export) => export.flush(slice).await,
            None => Flushed::Done,
        }
    }
}

#[cfg(test)]
#[path = "node_spans_test.rs"]
mod node_spans_test;
