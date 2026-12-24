use ostrel_e2e::raw_client::RawError;
#[cfg(target_os = "linux")]
use ostrel_e2e::raw_client::{RawClient, call_header};
#[cfg(target_os = "linux")]
use ostrel_e2e::wait::GRACE;
#[cfg(target_os = "linux")]
use ostrel_gateway_proto::ostrel::gateway::v1::{InvokeClientFrame, invoke_client_frame};
use tonic::{Code, Status};

use crate::refusal::refusal_of;

#[cfg(target_os = "linux")]
const ECONNREFUSED: i32 = 111;

fn transport_error_of(os_error: i32) -> RawError {
    let mut status = Status::new(Code::Unavailable, "transport error");
    status.set_source(std::sync::Arc::new(std::io::Error::from_raw_os_error(
        os_error,
    )));
    RawError::Status(status)
}

#[test]
fn running_out_of_file_descriptors_is_found_below_the_status_of_the_call() {
    let refused = refusal_of(&transport_error_of(24));

    assert_eq!(refused.os_error, Some(24));
}

#[test]
fn a_full_file_table_is_found_below_the_status_of_the_call() {
    assert_eq!(refusal_of(&transport_error_of(23)).os_error, Some(23));
}

#[test]
fn running_out_of_local_ports_is_found_below_the_status_of_the_call() {
    assert_eq!(refusal_of(&transport_error_of(99)).os_error, Some(99));
}

#[test]
fn a_refusal_keeps_the_text_of_the_error_it_was_made_from() {
    let error = transport_error_of(24);

    assert_eq!(refusal_of(&error).text, error.to_string());
}

#[test]
fn a_status_the_node_wrote_has_no_error_of_the_operating_system() {
    let refused = refusal_of(&RawError::Status(Status::new(
        Code::ResourceExhausted,
        "too many calls",
    )));

    assert_eq!(refused.os_error, None);
    assert!(!refused.unauthenticated);
    assert_eq!(
        refused.text,
        RawError::Status(Status::new(Code::ResourceExhausted, "too many calls")).to_string()
    );
}

#[test]
fn a_status_of_unauthenticated_is_told_apart_from_any_other_status() {
    let refused = refusal_of(&RawError::Status(Status::new(
        Code::Unauthenticated,
        "the access token has expired",
    )));

    assert!(refused.unauthenticated);
    assert_eq!(refused.os_error, None);
}

#[test]
fn a_transport_failure_is_not_an_authentication_refusal() {
    assert!(!refusal_of(&transport_error_of(24)).unauthenticated);
}

#[test]
fn an_error_that_is_not_a_status_has_no_error_of_the_operating_system() {
    let refused = refusal_of(&RawError::Closed);

    assert_eq!(refused.os_error, None);
    assert_eq!(refused.text, "the stream is closed");
}

/// An address the machine refuses by construction: a socket bound on a port of the kernel's choosing and never
/// listening, held by the test for its whole length, so that nobody else can listen on its port. Linux answers a
/// connection to such a socket with a reset, which is the error 111 the harness runs on.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_connection_the_machine_refuses_is_found_as_the_transport_builds_it() {
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let address = socket.local_addr().unwrap();
    let client = RawClient::with_token(&format!("http://{address}"), "token").unwrap();
    let mut call = client.invoke();
    call.send(InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(call_header(
            "any.v1.Op",
            Vec::new(),
        ))),
    })
    .await
    .unwrap();

    let error = call.next(GRACE).await.unwrap_err();

    assert_eq!(refusal_of(&error).os_error, Some(ECONNREFUSED));
    drop(socket);
}
