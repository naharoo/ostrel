//! The OTLP exporter a node's spans are sent through, built from `observability.otlp`.

use std::collections::HashMap;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use hyper::http::{Request, Response};
use opentelemetry_http::{HttpClient, HttpError};
use opentelemetry_otlp::{
    ExporterBuildError, Protocol, SpanExporter, WithExportConfig, WithHttpConfig, WithTonicConfig,
};
use ostrel_config::{OtlpConfig, OtlpProtocol};
use tonic::metadata::{Ascii, MetadataKey, MetadataMap, MetadataValue};
use tonic::transport::ClientTlsConfig;

/// How long one export may take before the collector is given up on.
pub const EXPORT_TIMEOUT: Duration = Duration::from_secs(10);

/// The largest answer of a collector that is read.
const MAX_ANSWER: usize = 4 * 1024 * 1024;

/// Why the headers of the collector are not usable. The text of a header is a secret and is never shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum HeadersError {
    #[error("entry {entry} is not name=value")]
    Malformed { entry: usize },
}

#[derive(Debug, thiserror::Error)]
pub enum OtlpSetupError {
    #[error("observability.otlp.headers is malformed: {0}")]
    Headers(#[from] HeadersError),
    #[error("the OTLP exporter cannot be built: {0}")]
    Build(#[from] ExporterBuildError),
}

/// The headers `name=value,name=value`, each split at its first `=`. An empty entry after a trailing comma is
/// ignored.
pub fn parse_headers(text: &str) -> Result<Vec<(String, String)>, HeadersError> {
    let mut headers = Vec::new();
    for (index, entry) in text.split(',').enumerate() {
        let entry_number = index + 1;
        if entry.trim().is_empty() && index + 1 == text.split(',').count() {
            continue;
        }
        let malformed = HeadersError::Malformed {
            entry: entry_number,
        };
        let (name, value) = entry.split_once('=').ok_or(malformed)?;
        let (name, value) = (name.trim(), value.trim());
        if name.is_empty() || MetadataKey::<Ascii>::from_bytes(name.as_bytes()).is_err() {
            return Err(malformed);
        }
        headers.push((name.to_owned(), value.to_owned()));
    }
    Ok(headers)
}

/// The exporter for `otlp`, sending `headers` with every export.
pub fn span_exporter(
    otlp: &OtlpConfig,
    headers: Option<&str>,
) -> Result<SpanExporter, OtlpSetupError> {
    let headers = headers.map(parse_headers).transpose()?.unwrap_or_default();
    let exporter = match otlp.protocol {
        OtlpProtocol::Grpc => {
            let mut metadata = MetadataMap::new();
            for (name, value) in &headers {
                let (Ok(name), Ok(value)) = (
                    MetadataKey::<Ascii>::from_bytes(name.as_bytes()),
                    MetadataValue::<Ascii>::try_from(value.as_str()),
                ) else {
                    return Err(HeadersError::Malformed { entry: 0 }.into());
                };
                let _previous = metadata.insert(name, value);
            }
            let builder = SpanExporter::builder()
                .with_tonic()
                .with_endpoint(otlp.endpoint.clone())
                .with_timeout(EXPORT_TIMEOUT)
                .with_metadata(metadata);
            if otlp.endpoint.starts_with("https://") {
                builder
                    .with_tls_config(ClientTlsConfig::new().with_native_roots())
                    .build()?
            } else {
                builder.build()?
            }
        }
        OtlpProtocol::Http => SpanExporter::builder()
            .with_http()
            .with_protocol(Protocol::HttpBinary)
            .with_endpoint(format!("{}/v1/traces", otlp.endpoint.trim_end_matches('/')))
            .with_timeout(EXPORT_TIMEOUT)
            .with_http_client(Collector::new()?)
            .with_headers(headers.into_iter().collect::<HashMap<_, _>>())
            .build()?,
    };
    Ok(exporter)
}

/// The HTTP client the exporter sends with: the workspace's own `reqwest`, bounded in time and in what it reads.
#[derive(Debug)]
struct Collector(reqwest::Client);

impl Collector {
    fn new() -> Result<Self, ExporterBuildError> {
        reqwest::Client::builder()
            .timeout(EXPORT_TIMEOUT)
            .build()
            .map(Self)
            .map_err(|error| {
                ExporterBuildError::InternalFailure(format!(
                    "the HTTP client of the exporter cannot be built: {error}"
                ))
            })
    }
}

#[async_trait]
impl HttpClient for Collector {
    async fn send_bytes(&self, request: Request<Bytes>) -> Result<Response<Bytes>, HttpError> {
        let request = reqwest::Request::try_from(request.map(reqwest::Body::from))?;
        let mut answer = self.0.execute(request).await?;
        let mut builder = Response::builder().status(answer.status());
        if let Some(headers) = builder.headers_mut() {
            *headers = answer.headers().clone();
        }
        let mut body = Vec::new();
        while let Some(chunk) = answer.chunk().await? {
            if body.len() + chunk.len() > MAX_ANSWER {
                return Err("the collector's answer is larger than 4 MiB".into());
            }
            body.extend_from_slice(&chunk);
        }
        Ok(builder.body(Bytes::from(body))?)
    }
}

#[cfg(test)]
#[path = "otlp_test.rs"]
mod otlp_test;
