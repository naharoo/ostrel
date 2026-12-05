//! A relay that counts the frames of a stream and swallows exactly the one a scenario names.

use ostrel_e2e::frame_relay::{Direction, FrameRelay, Rpc};
use ostrel_e2e::raw_client::{RawClient, RawError, call_header};
use ostrel_e2e::wait::GRACE;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{
    GetCallRequest, InvokeClientFrame, InvokeServerFrame, invoke_client_frame, invoke_server_frame,
};
use ostrel_testkit::billing_contract::{Invoices, pb as billing};
use prost::Message as _;
use tonic::Code;

use crate::support::{Test, cluster_serving_contracts};

fn header(order_id: &str) -> InvokeClientFrame {
    InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(call_header(
            Invoices::ISSUE,
            billing::IssueRequest {
                order_id: order_id.to_owned(),
            }
            .encode_to_vec(),
        ))),
    }
}

fn is_final(frame: &InvokeServerFrame) -> bool {
    matches!(frame.frame, Some(invoke_server_frame::Frame::Final(_)))
}

fn kinds(frames: Vec<InvokeServerFrame>) -> Vec<&'static str> {
    frames
        .into_iter()
        .filter_map(|frame| frame.frame)
        .filter_map(|frame| match frame {
            invoke_server_frame::Frame::Accepted(_) => Some("Accepted"),
            invoke_server_frame::Frame::Final(_) => Some("Final"),
            invoke_server_frame::Frame::Item(_)
            | invoke_server_frame::Frame::Credits(_)
            | invoke_server_frame::Frame::Progress(_)
            | invoke_server_frame::Frame::Branch(_)
            | invoke_server_frame::Frame::Moved(_)
            | invoke_server_frame::Frame::Keepalive(_) => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_relay_counts_the_frames_of_a_call_and_swallows_the_one_a_scenario_names() -> Test {
    let cluster = cluster_serving_contracts(2).await?;
    let _responder = cluster.responder(1, "warehouse", 2)?;
    let sdk = cluster.client(0).await?;
    cluster.until_serving(&sdk).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(0)]).await?;
    let through = RawClient::with_token(&relay.endpoint(), cluster.raw_client(0).await?.token())?;
    relay.swallow_next(Rpc::Invoke, Direction::ToClient, "Accepted")?;

    let mut first = through.invoke();
    first.send(header("relay-1")).await?;
    let first_frames = kinds(first.collect_until(GRACE, is_final).await?);
    let mut second = through.invoke();
    second.send(header("relay-2")).await?;
    let second_frames = kinds(second.collect_until(GRACE, is_final).await?);

    assert_eq!(first_frames, ["Final"]);
    assert_eq!(second_frames, ["Accepted", "Final"]);
    assert_eq!(relay.count(Rpc::Invoke, Direction::ToNode, "Header")?, 2);
    assert_eq!(
        relay.count(Rpc::Invoke, Direction::ToClient, "Accepted")?,
        2
    );
    assert_eq!(relay.count(Rpc::Invoke, Direction::ToClient, "Final")?, 2);
    assert_eq!(
        relay.swallowed(Rpc::Invoke, Direction::ToClient, "Accepted")?,
        1
    );
    assert_eq!(
        relay.swallowed(Rpc::Invoke, Direction::ToClient, "Final")?,
        0
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_relay_passes_a_unary_rpc_and_counts_its_request_and_its_response() -> Test {
    let cluster = cluster_serving_contracts(1).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(0)]).await?;
    let through = RawClient::with_token(&relay.endpoint(), cluster.raw_client(0).await?.token())?;

    let read = through
        .get_call(GetCallRequest {
            call_id: CallId::generate().to_string(),
            ..GetCallRequest::default()
        })
        .await;

    let Err(RawError::Status(status)) = read else {
        return Err(format!("the read answered {read:?}").into());
    };
    assert_eq!(status.code(), Code::NotFound);
    assert_eq!(relay.count(Rpc::GetCall, Direction::ToNode, "Request")?, 1);
    assert_eq!(
        relay.count(Rpc::GetCall, Direction::ToClient, "Response")?,
        0
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_through_the_relay_ends_with_the_status_the_node_refused_it_with() -> Test {
    let cluster = cluster_serving_contracts(1).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(0)]).await?;
    let unauthenticated = RawClient::with_token(&relay.endpoint(), "not-a-token")?;
    let mut call = unauthenticated.invoke();

    call.send(header("relay-3")).await?;
    let refused = call.next(GRACE).await;

    let Err(RawError::Status(status)) = refused else {
        return Err(format!("the stream answered {refused:?}").into());
    };
    assert_eq!(status.code(), Code::Unauthenticated);
    assert_eq!(status.message(), "the client access token is not valid");
    Ok(())
}
