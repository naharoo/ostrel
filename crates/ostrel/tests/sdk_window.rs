//! The release an embedded node judges the SDKs of its callers against, which a program can set so that a
//! scenario can present an SDK below the window: the binary's own release is 0.1.0, and nothing is below the
//! window of that line.

use std::error::Error;
use std::future::Future;
use std::sync::Arc;

use ostrel::dev::settings::DevSettings;
use ostrel::node::embedding::{BoundPorts, Embedding, dev_embedded};
use ostrel_backend::ManualClock;
use ostrel_core::sdk_support::SdkVersion;
use ostrel_gateway_proto::identifiers::Ts;
use ostrel_gateway_proto::ostrel::gateway::v1::GetCallRequest;
use ostrel_gateway_proto::ostrel::gateway::v1::gateway_client::GatewayClient;
use tonic::metadata::MetadataValue;
use tonic::transport::Channel;
use tonic::{Code, Status};

type Ok = Result<(), Box<dyn Error>>;

const A_CALL: &str = "c_01890000-0000-7000-8000-000000000000";

fn release(version: &str) -> Result<SdkVersion, Box<dyn Error>> {
    Ok(version.parse()?)
}

/// Runs an embedded dev node, serving `release` where one is given, while `body` asks it things.
async fn with_node<Body, Asking>(release: Option<SdkVersion>, body: Body) -> Ok
where
    Body: FnOnce(BoundPorts) -> Asking,
    Asking: Future<Output = Ok>,
{
    let settings = DevSettings::built_in().on_free_ports();
    let (embedding, bound) = Embedding::on(Arc::new(ManualClock::new(Ts::UNIX_EPOCH)));
    let embedding = match release {
        Some(release) => embedding.serving_release(release),
        None => embedding,
    };
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let node = async {
        dev_embedded(&settings, embedding, async {
            drop(stopped.await);
        })
        .await
    };
    let driving = async {
        let ports = bound.await?;
        let driven = body(ports).await;
        let _stopped = stop.send(());
        driven
    };
    let (served, driven) = tokio::join!(Box::pin(node), driving);
    served?;
    driven
}

/// What the node answers a `GetCall` from the SDK `sdk`.
async fn asked_by(ports: &BoundPorts, sdk: &str) -> Result<Status, Box<dyn Error>> {
    let address = ports.listener("dev").ok_or("no data listener")?;
    let channel = Channel::from_shared(format!("http://{address}"))?
        .connect()
        .await?;
    let mut request = tonic::Request::new(GetCallRequest {
        call_id: A_CALL.to_owned(),
        include_result: false,
        on_behalf_of: String::new(),
    });
    request
        .metadata_mut()
        .insert("ostrel-sdk", MetadataValue::try_from(sdk)?);
    GatewayClient::new(channel)
        .get_call(request)
        .await
        .err()
        .ok_or_else(|| "the node answered a call nobody made".into())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_serving_a_later_line_refuses_an_sdk_of_an_earlier_one_by_name() -> Ok {
    with_node(Some(release("1.0.0")?), |ports| async move {
        let refused = asked_by(&ports, "ostrel-sdk/0.1.0").await?;

        assert_eq!(refused.code(), Code::FailedPrecondition);
        assert_eq!(
            refused.message(),
            "the sdk of this request is older than this release of Ostrel serves"
        );
        assert!(
            refused.metadata().get("ostrel-detail-code").is_none(),
            "the refusal of an sdk names no detail code"
        );
        Ok(())
    })
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_sdk_is_served_by_a_node_of_the_binarys_own_release() -> Ok {
    with_node(None, |ports| async move {
        let answered = asked_by(&ports, "ostrel-sdk/0.1.0").await?;

        assert_eq!(
            answered.code(),
            Code::NotFound,
            "past the sdk check, to the call"
        );
        Ok(())
    })
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_serving_a_later_line_serves_an_sdk_of_that_line() -> Ok {
    with_node(Some(release("1.0.0")?), |ports| async move {
        let answered = asked_by(&ports, "ostrel-sdk/1.0.0").await?;

        assert_eq!(
            answered.code(),
            Code::NotFound,
            "past the sdk check, to the call"
        );
        Ok(())
    })
    .await
}
