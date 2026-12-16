//! The OTLP exporter a node's spans are sent through, built from `observability.otlp`.

use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use hyper::http::header::{CONTENT_ENCODING, CONTENT_TYPE, USER_AGENT};
use hyper::http::{HeaderMap, HeaderName, HeaderValue, Request, Response};
use opentelemetry_http::{HttpClient, HttpError};
use opentelemetry_otlp::{
    ExporterBuildError, Protocol, SpanExporter, WithExportConfig, WithHttpConfig, WithTonicConfig,
};
use ostrel_config::{OtlpConfig, OtlpProtocol};
use tonic::metadata::{Ascii, MetadataKey, MetadataMap, MetadataValue};
use tonic::service::Interceptor;
use tonic::transport::ClientTlsConfig;
use tonic::{Request as GrpcRequest, Status};

use crate::version;

/// How long one export may take before the collector is given up on.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(10);

/// The largest answer of a collector that is read.
const MAX_ANSWER: usize = 4 * 1024 * 1024;

/// Why the headers of the collector are not usable. The text of a header is a secret and is never shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum HeadersError {
    #[error("entry {entry} is not a usable name=value")]
    Malformed { entry: usize },
}

#[derive(Debug, thiserror::Error)]
pub enum OtlpSetupError {
    #[error("observability.otlp.headers is malformed: {0}")]
    Headers(#[from] HeadersError),
    #[error("the OTLP exporter cannot be built: {0}")]
    Build(#[from] ExporterBuildError),
}

/// The headers `name=value,name=value`, each split at its first `=` and its value percent-decoded as the
/// `OTEL_EXPORTER_OTLP_HEADERS` format has it. An empty entry after a trailing comma is ignored. A name or a
/// value that either protocol could not send refuses the whole text, naming the entry by its number from 1.
pub(crate) fn parse_headers(text: &str) -> Result<HeaderMap, HeadersError> {
    let entries = text.split(',').count();
    let mut headers = HeaderMap::new();
    for (index, entry) in text.split(',').enumerate() {
        if entry.trim().is_empty() && index + 1 == entries {
            continue;
        }
        let malformed = HeadersError::Malformed { entry: index + 1 };
        let (name, value) = entry.split_once('=').ok_or(malformed)?;
        let name = name.trim();
        let value = percent_decoded(value.trim()).ok_or(malformed)?;
        if MetadataKey::<Ascii>::from_bytes(name.as_bytes()).is_err()
            || MetadataValue::<Ascii>::try_from(value.as_str()).is_err()
        {
            return Err(malformed);
        }
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_invalid| malformed)?;
        let mut value = HeaderValue::from_str(&value).map_err(|_invalid| malformed)?;
        value.set_sensitive(true);
        let _previous = headers.insert(name, value);
    }
    Ok(headers)
}

fn percent_decoded(text: &str) -> Option<String> {
    let mut decoded = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = char::from(bytes.next()?).to_digit(16)?;
            let low = char::from(bytes.next()?).to_digit(16)?;
            decoded.push(u8::try_from(high * 16 + low).ok()?);
        } else {
            decoded.push(byte);
        }
    }
    String::from_utf8(decoded).ok()
}

/// The exporter for `otlp`, sending `headers` with every export.
///
/// The config is the only source of what is sent: `opentelemetry-otlp` merges `OTEL_EXPORTER_OTLP_HEADERS` and
/// the compression variables into what its builders produce, so the headers a request carries are replaced by
/// the config's at the last step on both protocols. The endpoint, the protocol and the timeout are set
/// explicitly, which the builders prefer to their variables, and an endpoint with a scheme is not changed by the
/// insecure variable.
pub(crate) fn span_exporter(
    otlp: &OtlpConfig,
    headers: Option<&str>,
) -> Result<SpanExporter, OtlpSetupError> {
    let headers = headers.map(parse_headers).transpose()?.unwrap_or_default();
    let exporter = match otlp.protocol {
        OtlpProtocol::Grpc => {
            let builder = SpanExporter::builder()
                .with_tonic()
                .with_endpoint(otlp.endpoint.clone())
                .with_timeout(EXPORT_TIMEOUT)
                .with_interceptor(ConfigMetadata(MetadataMap::from_headers(headers)));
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
            .with_http_client(ExportClient::new(headers)?)
            .build()?,
    };
    Ok(exporter)
}

/// Gives every gRPC export the metadata of the config and none other.
#[derive(Clone)]
struct ConfigMetadata(MetadataMap);

impl Interceptor for ConfigMetadata {
    fn call(&mut self, mut request: GrpcRequest<()>) -> Result<GrpcRequest<()>, Status> {
        *request.metadata_mut() = self.0.clone();
        Ok(request)
    }
}

/// The HTTP client the exporter sends with: the workspace's own `reqwest`, bounded in time and in what it reads,
/// that follows no redirect and sends the headers of the config only.
#[derive(Debug)]
struct ExportClient {
    client: reqwest::Client,
    headers: HeaderMap,
}

impl ExportClient {
    fn new(headers: HeaderMap) -> Result<Self, ExporterBuildError> {
        reqwest::Client::builder()
            .timeout(EXPORT_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map(|client| Self { client, headers })
            .map_err(|error| {
                ExporterBuildError::InternalFailure(format!(
                    "the HTTP client of the exporter cannot be built: {error}"
                ))
            })
    }

    /// `request` with the content type it was built with, the node's user agent and the headers of the config,
    /// and no other header. A compressed body is refused: no compression is configured.
    fn restricted(&self, request: Request<Bytes>) -> Result<Request<Bytes>, HttpError> {
        let (mut parts, body) = request.into_parts();
        if parts.headers.contains_key(CONTENT_ENCODING) {
            return Err("the export is compressed, and no compression is configured".into());
        }
        let content_type = parts.headers.remove(CONTENT_TYPE);
        parts.headers.clear();
        if let Some(content_type) = content_type {
            let _previous = parts.headers.insert(CONTENT_TYPE, content_type);
        }
        let _previous = parts.headers.insert(
            USER_AGENT,
            HeaderValue::from_str(&format!("ostrel/{}", version::BINARY_VERSION))?,
        );
        for (name, value) in &self.headers {
            let _previous = parts.headers.insert(name.clone(), value.clone());
        }
        Ok(Request::from_parts(parts, body))
    }
}

#[async_trait]
impl HttpClient for ExportClient {
    async fn send_bytes(&self, request: Request<Bytes>) -> Result<Response<Bytes>, HttpError> {
        let request = self.restricted(request)?;
        let request = reqwest::Request::try_from(request.map(reqwest::Body::from))?;
        let mut answer = self.client.execute(request).await?;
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
