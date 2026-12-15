use std::time::Duration;

use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::trace::v1::ResourceSpans;
use prost::Message;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::*;

const BOUND: Duration = Duration::from_secs(30);

#[tokio::test]
async fn an_http_collector_keeps_the_path_the_headers_and_the_spans_of_a_request_and_answers_ok() {
    let collector = Collector::http().await.expect("a loopback port is free");
    let mut request = ExportTraceServiceRequest::default();
    request.resource_spans.push(ResourceSpans::default());
    let body = request.encode_to_vec();
    let mut stream = TcpStream::connect(collector.endpoint().trim_start_matches("http://"))
        .await
        .expect("the collector listens");
    let head = format!(
        "POST /v1/traces HTTP/1.1\r\nHost: collector\r\nX-Token: abc\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(&body).await.unwrap();
    let mut answer = String::new();
    let _read = stream.read_to_string(&mut answer).await.unwrap();
    assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");
    let received = tokio::time::timeout(BOUND, collector.until_exports(1))
        .await
        .expect("the request was kept");
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].path, "/v1/traces");
    assert!(
        received[0]
            .headers
            .contains(&("x-token".to_owned(), "abc".to_owned()))
    );
    assert_eq!(received[0].spans, vec![]);
}

#[tokio::test]
async fn a_redirecting_http_collector_keeps_the_request_and_answers_with_the_target_and_the_same_path()
 {
    let collector = Collector::http_redirecting_to("http://target.example:1234")
        .await
        .expect("a loopback port is free");
    let mut request = ExportTraceServiceRequest::default();
    request.resource_spans.push(ResourceSpans::default());
    let body = request.encode_to_vec();
    let mut stream = TcpStream::connect(collector.endpoint().trim_start_matches("http://"))
        .await
        .expect("the collector listens");
    let head = format!(
        "POST /v1/traces HTTP/1.1\r\nHost: collector\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(&body).await.unwrap();
    let mut answer = String::new();
    let _read = stream.read_to_string(&mut answer).await.unwrap();
    assert!(
        answer.starts_with(
            "HTTP/1.1 307 Temporary Redirect\r\nlocation: http://target.example:1234/v1/traces\r\n"
        ),
        "{answer}"
    );
    let received = tokio::time::timeout(BOUND, collector.until_exports(1))
        .await
        .expect("the request was kept");
    assert_eq!(received[0].path, "/v1/traces");
}

#[tokio::test]
async fn a_silent_collector_counts_the_export_that_reached_it_though_it_never_answers_or_keeps_it()
{
    use opentelemetry_proto::tonic::collector::trace::v1::trace_service_client::TraceServiceClient;

    let collector = Collector::silent_grpc()
        .await
        .expect("a loopback port is free");
    let mut client = TraceServiceClient::connect(collector.endpoint())
        .await
        .expect("the collector listens");
    let sending =
        tokio::spawn(async move { client.export(ExportTraceServiceRequest::default()).await });

    tokio::time::timeout(BOUND, collector.until_arrivals(1))
        .await
        .expect("the export reached the collector");

    assert_eq!(collector.received(), vec![]);
    sending.abort();
}
