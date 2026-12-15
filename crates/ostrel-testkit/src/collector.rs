//! An OTLP collector a test owns: it accepts spans over gRPC or HTTP, keeps what it was sent, and can be made
//! never to answer.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use opentelemetry_proto::tonic::collector::trace::v1::trace_service_server::{
    TraceService, TraceServiceServer,
};
use opentelemetry_proto::tonic::collector::trace::v1::{
    ExportTraceServiceRequest, ExportTraceServiceResponse,
};
use opentelemetry_proto::tonic::trace::v1::Span;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tonic::transport::Server;
use tonic::transport::server::TcpIncoming;
use tonic::{Request, Response, Status};

/// What a collector was sent by one export.
#[derive(Debug, Clone, PartialEq)]
pub struct Received {
    /// Request headers (gRPC metadata or HTTP headers) as lowercase name and value.
    pub headers: Vec<(String, String)>,
    /// `service.name` and the other resource attributes of the first resource, as `key=value`.
    pub resource: Vec<String>,
    pub spans: Vec<Span>,
    /// The path of an HTTP request; empty for gRPC.
    pub path: String,
}

#[derive(Default)]
struct Inbox {
    received: Mutex<Vec<Received>>,
    /// The exports that reached the collector, answered or not.
    arrivals: AtomicUsize,
    arrived: Notify,
}

impl Inbox {
    fn arrive(&self) {
        let _before = self.arrivals.fetch_add(1, Ordering::SeqCst);
        self.arrived.notify_waiters();
    }

    fn keep(&self, received: Received) {
        self.received
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(received);
        self.arrived.notify_waiters();
    }
}

/// A running collector. Dropping it stops it.
pub struct Collector {
    address: SocketAddr,
    inbox: Arc<Inbox>,
    server: JoinHandle<()>,
}

impl Drop for Collector {
    fn drop(&mut self) {
        self.server.abort();
    }
}

struct Traces {
    inbox: Arc<Inbox>,
    silent: bool,
}

#[tonic::async_trait]
impl TraceService for Traces {
    async fn export(
        &self,
        request: Request<ExportTraceServiceRequest>,
    ) -> Result<Response<ExportTraceServiceResponse>, Status> {
        self.inbox.arrive();
        if self.silent {
            std::future::pending::<()>().await;
        }
        let headers = request
            .metadata()
            .iter()
            .filter_map(|entry| match entry {
                tonic::metadata::KeyAndValueRef::Ascii(key, value) => value
                    .to_str()
                    .ok()
                    .map(|value| (key.as_str().to_owned(), value.to_owned())),
                tonic::metadata::KeyAndValueRef::Binary(..) => None,
            })
            .collect();
        self.inbox
            .keep(received_from(request.into_inner(), headers, String::new()));
        Ok(Response::new(ExportTraceServiceResponse::default()))
    }
}

fn received_from(
    request: ExportTraceServiceRequest,
    headers: Vec<(String, String)>,
    path: String,
) -> Received {
    let resource = request
        .resource_spans
        .first()
        .and_then(|spans| spans.resource.as_ref())
        .map_or_else(Vec::new, |resource| {
            resource
                .attributes
                .iter()
                .map(|attribute| {
                    let value = match attribute
                        .value
                        .as_ref()
                        .and_then(|value| value.value.as_ref())
                    {
                        Some(
                            opentelemetry_proto::tonic::common::v1::any_value::Value::StringValue(
                                text,
                            ),
                        ) => text.clone(),
                        other => format!("{other:?}"),
                    };
                    format!("{}={value}", attribute.key)
                })
                .collect()
        });
    let spans = request
        .resource_spans
        .into_iter()
        .flat_map(|resource| resource.scope_spans)
        .flat_map(|scope| scope.spans)
        .collect();
    Received {
        headers,
        resource,
        spans,
        path,
    }
}

impl Collector {
    /// A gRPC collector on a free port of the loopback interface.
    pub async fn grpc() -> std::io::Result<Self> {
        Self::serving_grpc(false).await
    }

    /// A gRPC collector that accepts connections and never answers an export.
    pub async fn silent_grpc() -> std::io::Result<Self> {
        Self::serving_grpc(true).await
    }

    async fn serving_grpc(silent: bool) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let inbox = Arc::new(Inbox::default());
        let service = TraceServiceServer::new(Traces {
            inbox: Arc::clone(&inbox),
            silent,
        });
        let incoming = TcpIncoming::from(listener);
        let server = tokio::spawn(async move {
            let _ended = Server::builder()
                .add_service(service)
                .serve_with_incoming(incoming)
                .await;
        });
        Ok(Self {
            address,
            inbox,
            server,
        })
    }

    /// An HTTP/protobuf collector: it answers every request with an empty `200`, and keeps the spans of those
    /// that are valid protobuf.
    pub async fn http() -> std::io::Result<Self> {
        Self::serving_http(None).await
    }

    /// An HTTP/protobuf collector that keeps the spans it is sent, then answers `307` with the same path on
    /// `target`, a collector's endpoint.
    pub async fn http_redirecting_to(target: &str) -> std::io::Result<Self> {
        Self::serving_http(Some(Arc::from(target))).await
    }

    async fn serving_http(redirect_to: Option<Arc<str>>) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let inbox = Arc::new(Inbox::default());
        let kept = Arc::clone(&inbox);
        let server = tokio::spawn(async move {
            while let Ok((stream, _peer)) = listener.accept().await {
                drop(tokio::spawn(answer_http(
                    stream,
                    Arc::clone(&kept),
                    redirect_to.clone(),
                )));
            }
        });
        Ok(Self {
            address,
            inbox,
            server,
        })
    }

    /// The URL an exporter is configured with.
    pub fn endpoint(&self) -> String {
        format!("http://{}", self.address)
    }

    /// Everything received so far.
    pub fn received(&self) -> Vec<Received> {
        self.inbox
            .received
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Waits until at least `exports` gRPC exports reached the collector, answered or not, as a silent one
    /// never answers. A test bounds the wait itself.
    pub async fn until_arrivals(&self, exports: usize) {
        loop {
            let arrived = self.inbox.arrived.notified();
            tokio::pin!(arrived);
            arrived.as_mut().enable();
            if self.inbox.arrivals.load(Ordering::SeqCst) >= exports {
                return;
            }
            arrived.await;
        }
    }

    /// Waits until at least `exports` exports arrived. A test bounds the wait itself.
    pub async fn until_exports(&self, exports: usize) -> Vec<Received> {
        loop {
            let arrived = self.inbox.arrived.notified();
            tokio::pin!(arrived);
            arrived.as_mut().enable();
            let received = self.received();
            if received.len() >= exports {
                return received;
            }
            arrived.await;
        }
    }
}

async fn answer_http(
    mut stream: tokio::net::TcpStream,
    inbox: Arc<Inbox>,
    redirect_to: Option<Arc<str>>,
) {
    let Some((head, body)) = read_request(&mut stream).await else {
        return;
    };
    let mut lines = head.lines();
    let path = lines
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .unwrap_or_default()
        .to_owned();
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let answer = match &redirect_to {
        Some(target) => format!(
            "HTTP/1.1 307 Temporary Redirect\r\nlocation: {target}{path}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
        ),
        None => "HTTP/1.1 200 OK\r\ncontent-type: application/x-protobuf\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_owned(),
    };
    if let Ok(request) = prost::Message::decode(body.as_slice()) {
        inbox.keep(received_from(request, headers, path));
    }
    let _written = stream.write_all(answer.as_bytes()).await;
}

/// The head and the body of one HTTP/1 request, whose body is as long as its `content-length` says.
async fn read_request(stream: &mut tokio::net::TcpStream) -> Option<(String, Vec<u8>)> {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            let (head, rest) = buffer.split_at(end + 4);
            let head = String::from_utf8_lossy(head).into_owned();
            let length = head
                .to_ascii_lowercase()
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if rest.len() >= length {
                return Some((head, rest.get(..length)?.to_vec()));
            }
        }
        let read = stream
            .read(&mut chunk)
            .await
            .ok()
            .filter(|read| *read > 0)?;
        buffer.extend_from_slice(chunk.get(..read)?);
    }
}

#[cfg(test)]
#[path = "collector_test.rs"]
mod collector_test;
