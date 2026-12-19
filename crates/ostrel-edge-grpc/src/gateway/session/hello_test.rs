use ostrel_core::capabilities::StreamsCapability;
use ostrel_core::responders::{RegistrationRequest, ResumeRequest};
use ostrel_core::sdk_support::SdkSupport;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{Register, Resume, SessionClientFrame};
use std::collections::BTreeMap;
use std::collections::HashMap;
use tonic::Code;

use super::*;
use crate::gateway::frame_stream::frame_channel;
use crate::gateway::session::frames::wire_attempt;
use crate::gateway::test_support::{SDK_NAMED, attempt_of, refused};

fn hello() -> wire::Hello {
    wire::Hello {
        sdk: "ostrel-rust".to_owned(),
        sdk_version: "1.9.0".to_owned(),
        protocol: "ostrel.gateway.v1".to_owned(),
        capabilities: vec!["resume".to_owned()],
        resume: None,
    }
}

fn metadata_sdk(named: Option<&str>) -> MetadataSdk {
    MetadataSdk {
        support: SdkSupport::Supported,
        named: named.map(|named| named.parse().expect("an sdk")),
    }
}

/// The first frame of a Session whose client sent `frames`, read as the conversation reads it.
async fn first(frames: &[SessionClientFrame]) -> Result<wire::Hello, Status> {
    read_first(frames, None).await
}

/// The first frame of a Session whose stream broke with `status` instead of carrying one.
async fn first_of_broken(status: Status) -> Result<wire::Hello, Status> {
    read_first(&[], Some(status)).await
}

async fn read_first(
    frames: &[SessionClientFrame],
    broken: Option<Status>,
) -> Result<wire::Hello, Status> {
    let (client, stream) = frame_channel::<SessionClientFrame>();
    for frame in frames {
        client.send(frame.clone()).await.expect("the buffer holds");
    }
    if let Some(status) = broken {
        client.fail(status).await;
    }
    drop(client);
    let mut stream: ClientFrames<SessionClientFrame> = Box::pin(stream);
    first_hello(&mut stream).await
}

fn frame(frame: Frame) -> SessionClientFrame {
    SessionClientFrame { frame: Some(frame) }
}

fn register() -> Register {
    Register {
        reg_ref: "the-orders".to_owned(),
        reg_id: String::new(),
        group: "orders".to_owned(),
        ops: vec!["acme.orders.v1.Orders/Create".to_owned()],
        capacity: 2,
        descriptor_set: b"the contract".to_vec(),
        descriptor_hash: "sha256:abc".to_owned(),
        labels: HashMap::new(),
    }
}

#[tokio::test]
async fn the_first_frame_of_a_session_must_be_its_hello() {
    let violation = first(&[frame(Frame::Drain(wire::Drain {}))])
        .await
        .expect_err("a session opens with a hello");

    assert_eq!(
        refused(&violation),
        (
            Code::InvalidArgument,
            "the first frame of a session must be its hello"
        )
    );
}

#[tokio::test]
async fn a_session_whose_client_sends_nothing_at_all_is_refused() {
    let violation = first(&[]).await.expect_err("a session opens with a hello");

    assert_eq!(
        refused(&violation),
        (
            Code::InvalidArgument,
            "the session stream ended before its hello frame"
        )
    );
}

#[tokio::test]
async fn the_hello_that_opens_a_session_is_read() {
    let read = first(&[frame(Frame::Hello(hello()))])
        .await
        .expect("the hello is read");

    assert_eq!(read, hello());
}

#[test]
fn a_hello_that_names_the_sdk_its_metadata_names_agrees_with_it() {
    assert_eq!(agreed_sdk(&hello(), &metadata_sdk(Some(SDK_NAMED))), Ok(()));
}

#[test]
fn a_hello_that_names_no_sdk_leaves_its_metadata_to_speak_for_it() {
    let silent = wire::Hello {
        sdk: String::new(),
        sdk_version: String::new(),
        ..hello()
    };

    assert_eq!(agreed_sdk(&silent, &metadata_sdk(Some(SDK_NAMED))), Ok(()));
}

#[test]
fn a_hello_that_names_a_pre_release_of_the_version_its_metadata_names_agrees_with_it() {
    let candidate = wire::Hello {
        sdk_version: "1.9.0-rc.1".to_owned(),
        ..hello()
    };

    assert_eq!(
        agreed_sdk(&candidate, &metadata_sdk(Some(SDK_NAMED))),
        Ok(())
    );
}

#[test]
fn a_hello_that_names_another_sdk_than_its_metadata_is_refused() {
    let another = wire::Hello {
        sdk_version: "1.2.0".to_owned(),
        ..hello()
    };

    let violation = agreed_sdk(&another, &metadata_sdk(Some(SDK_NAMED)))
        .expect_err("the two identities disagree");

    assert_eq!(
        refused(&violation.status()),
        (
            Code::InvalidArgument,
            "the hello names the sdk ostrel-rust/1.2.0 and the ostrel-sdk metadata names ostrel-rust/1.9.0"
        )
    );
}

#[test]
fn a_hello_that_names_an_sdk_its_metadata_does_not_is_refused() {
    let violation =
        agreed_sdk(&hello(), &metadata_sdk(None)).expect_err("the metadata names no sdk");

    assert_eq!(
        refused(&violation.status()),
        (
            Code::InvalidArgument,
            "the hello names the sdk ostrel-rust/1.9.0 and the ostrel-sdk metadata names none"
        )
    );
}

#[test]
fn a_hello_whose_sdk_this_node_cannot_read_is_refused() {
    let unreadable = wire::Hello {
        sdk_version: "one".to_owned(),
        ..hello()
    };

    let violation = agreed_sdk(&unreadable, &metadata_sdk(Some(SDK_NAMED)))
        .expect_err("the hello names no sdk");

    assert_eq!(
        refused(&violation.status()),
        (
            Code::InvalidArgument,
            "the hello does not name an sdk: an sdk version is `<major>.<minor>.<patch>`"
        )
    );
}

#[test]
fn a_register_frame_travels_to_the_core_with_every_value_as_the_responder_wrote_it() {
    assert_eq!(
        registration(register()),
        RegistrationRequest {
            reg_id: None,
            group: "orders".to_owned(),
            ops: vec!["acme.orders.v1.Orders/Create".to_owned()],
            capacity: 2,
            descriptor_set: b"the contract".to_vec(),
            descriptor_hash: "sha256:abc".to_owned(),
            labels: BTreeMap::new(),
        }
    );
}

#[test]
fn the_labels_of_a_register_frame_travel_to_the_core_as_the_responder_wrote_them() {
    let labelled = Register {
        labels: [
            ("color".to_owned(), "red".to_owned()),
            (String::new(), "nameless".to_owned()),
        ]
        .into_iter()
        .collect(),
        ..register()
    };

    assert_eq!(
        registration(labelled).labels,
        BTreeMap::from([
            ("color".to_owned(), "red".to_owned()),
            (String::new(), "nameless".to_owned()),
        ])
    );
}

#[test]
fn a_register_frame_of_a_resume_names_the_registration_it_keeps() {
    let kept = Register {
        reg_id: "r_0192f8a4-7b3c-7d2e-9f10-112233445566".to_owned(),
        ..register()
    };

    assert_eq!(
        registration(kept).reg_id,
        Some("r_0192f8a4-7b3c-7d2e-9f10-112233445566".to_owned())
    );
}

#[test]
fn a_resume_carries_the_registrations_to_re_bind_and_the_attempts_still_in_flight() {
    let call_id = CallId::generate();
    let attempt = attempt_of(call_id);

    assert_eq!(
        resumed(Resume {
            previous_session_id: "s_before".to_owned(),
            registrations: vec![register()],
            in_flight: vec![wire_attempt(&attempt)],
        }),
        Ok(ResumeRequest {
            registrations: vec![registration(register())],
            in_flight: vec![attempt],
        })
    );
}

#[test]
fn a_resume_that_names_an_attempt_of_no_call_is_refused() {
    let violation = resumed(Resume {
        previous_session_id: String::new(),
        registrations: Vec::new(),
        in_flight: vec![wire::AttemptRef {
            call_id: "not-a-call".to_owned(),
            branch: String::new(),
            attempt: 1,
        }],
    })
    .expect_err("a resume names attempts of calls");

    assert_eq!(
        refused(&violation.status()),
        (
            Code::InvalidArgument,
            "the frame names no attempt: identifier must start with `c_`"
        )
    );
}

#[tokio::test]
async fn a_session_whose_stream_breaks_before_its_hello_carries_the_status_it_broke_with() {
    let broken = first_of_broken(Status::unavailable("the connection broke"))
        .await
        .expect_err("a stream that broke carries no hello");

    assert_eq!(
        refused(&broken),
        (Code::Unavailable, "the connection broke")
    );
}

fn listing(capabilities: &[&str]) -> wire::Hello {
    wire::Hello {
        capabilities: capabilities.iter().map(|&name| name.to_owned()).collect(),
        ..hello()
    }
}

#[test]
fn a_hello_lists_streams_when_a_capability_of_that_exact_name_is_listed() {
    for listed in [
        vec!["streams"],
        vec!["resume", "streams"],
        vec!["streams", "resume", "drain_ack"],
    ] {
        assert_eq!(
            streams_of(&listing(&listed)),
            StreamsCapability::Listed,
            "{listed:?}"
        );
    }
}

#[test]
fn a_hello_lists_no_streams_when_no_capability_has_that_exact_name() {
    for listed in [
        vec![],
        vec![""],
        vec!["resume", "progress", "drain_ack"],
        vec!["stream"],
        vec!["Streams"],
        vec!["streams "],
        vec!["streams,resume"],
        vec!["xstreams"],
    ] {
        assert_eq!(
            streams_of(&listing(&listed)),
            StreamsCapability::NotListed,
            "{listed:?}"
        );
    }
}

#[test]
fn the_protocol_a_node_serves_is_the_package_of_its_service() {
    assert_eq!(
        format!("{PROTOCOL}.Gateway"),
        ostrel_gateway_proto::ostrel::gateway::v1::gateway_server::SERVICE_NAME
    );
}
