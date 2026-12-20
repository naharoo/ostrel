//! What a node does for a client that waits for credit when the notification of the grant is lost. A node reads the
//! grant of the channel a client writes at each poll while the client has used all the items or all the bytes it
//! was told, and while the bytes it has left are fewer than the largest item of the op: the node cannot know the
//! size of the item such a client waits to send.

use ostrel_core::armed_waits::{STREAM_POLL_LABEL, instance_label};
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::descriptors::Contract;
use ostrel_e2e::interference::Interventions;
use ostrel_e2e::raw_client::{RawStream, call_header};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::StreamOptions;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Credits, Invocation, InvokeClientFrame, InvokeServerFrame, Item, SessionCredits,
    invoke_client_frame, invoke_server_frame, session_client_frame, session_server_frame,
};

use std::time::Duration;

use crate::session::{Session, next_frame};
use crate::stream_capability::{CALLER_WITH_STREAMS, UPLOAD, streaming_billing};
use crate::stream_invocation::{header_frame, invocation_of, item, serving};
use crate::support::{
    BILLING_PACKAGE, Test, accepted_call_id, cluster_with, on_a_manual_clock,
    with_tokens_out_of_reach_of_the_clock,
};

/// The window of the op of these scenarios: four items and twenty bytes, which four items of five bytes use up
/// and three of them leave five bytes of.
fn window_of_four_items_and_twenty_bytes(options: &mut ostrel_gateway_proto::ostrel::OpOptions) {
    options.stream = Some(StreamOptions {
        window_items: Some(4),
        window_bytes: Some(20),
        max_item_bytes: Some(10),
        max_items: Some(9),
        ..StreamOptions::default()
    });
}

/// The credit a Responder grants once its caller waits for it: two items and ten bytes.
const GRANT_ITEMS: u32 = 2;
const GRANT_BYTES: u64 = 10;

/// The first call of the `Upload` op a Responder on the second node serves, from a raw caller on the first.
struct Upload {
    cluster: Cluster,
    call: RawStream<InvokeClientFrame, InvokeServerFrame>,
    session: Session,
    call_id: CallId,
    invocation: Invocation,
}

/// The call of a caller that sent `items`, the first in the header, and whose Responder read them all. With
/// `losing_notifications` the first node loses every notification of stream activity before the call opens, so
/// that the node passes over the channels once, when the call is accepted, and never again.
async fn upload_whose_caller_sent(
    items: &[&str],
    losing_notifications: bool,
) -> Result<Upload, Box<dyn std::error::Error>> {
    let mut options = on_a_manual_clock(2);
    options.extra.interference = true;
    let cluster = cluster_with(with_tokens_out_of_reach_of_the_clock(options)).await?;
    let contract: Contract = streaming_billing()?.with_op_options(
        "Invoices",
        "Upload",
        window_of_four_items_and_twenty_bytes,
    )?;
    let pushed = cluster
        .push_everywhere(0, BILLING_PACKAGE, &contract.descriptor_set)
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    let mut session = serving(&cluster.raw_client(1).await?, &contract, UPLOAD).await?;
    if losing_notifications {
        lose_stream_activity(&cluster)?;
    }
    let mut call = cluster
        .raw_client(0)
        .await?
        .invoke_listing(CALLER_WITH_STREAMS);
    let [first, rest @ ..] = items else {
        return Err("a call is opened with an item".into());
    };
    call.send(header_frame(call_header(UPLOAD, item(first))))
        .await?;
    let call_id = accepted_call_id(&mut call).await?;
    let invocation = invocation_of(&mut session).await?;
    for (offset, name) in rest.iter().enumerate() {
        let seq = u64::try_from(offset)? + 2;
        call.send(InvokeClientFrame {
            frame: Some(invoke_client_frame::Frame::Item(Item {
                seq,
                payload: item(name),
            })),
        })
        .await?;
        let read = next_frame(&mut session).await?;
        let session_server_frame::Frame::Item(read) = read else {
            return Err(format!("the Responder was sent {read:?}, not item {seq}").into());
        };
        assert_eq!((read.seq, read.payload), (seq, item(name)));
    }
    Ok(Upload {
        cluster,
        call,
        session,
        call_id,
        invocation,
    })
}

fn lose_stream_activity(cluster: &Cluster) -> Result<String, Box<dyn std::error::Error>> {
    let launch = cluster
        .nodes
        .first()
        .ok_or("the caller's node is no node")?
        .launch_token()
        .to_owned();
    Interventions::in_dir(cluster.dir().to_path_buf())
        .drop_notifications(&launch, "StreamActivity")?;
    Ok(launch)
}

impl Upload {
    fn poll_label(&self) -> String {
        instance_label(STREAM_POLL_LABEL, &self.call_id)
    }

    /// Has the first node lose every notification of stream activity from now on, and the Responder grant its
    /// caller more credit: the grant is in the Backend, and its notification is lost.
    async fn grants_with_the_notification_lost(&self) -> Test {
        let launch = lose_stream_activity(&self.cluster)?;
        self.session
            .send(crate::session::frame(
                session_client_frame::Frame::StreamCredits(SessionCredits {
                    r#ref: self.invocation.r#ref.clone(),
                    items: GRANT_ITEMS,
                    bytes: GRANT_BYTES,
                }),
            ))
            .await?;
        let id = self.call_id.to_string();
        ostrel_e2e::wait::until(
            "the grant in the Backend",
            ostrel_e2e::wait::GRACE,
            || async {
                (self.cluster.redis.call_field(&id, "s:up:gseq").await.ok()?
                    == (4 + GRANT_ITEMS).to_string())
                .then_some(())
            },
        )
        .await?;
        Interventions::in_dir(self.cluster.dir().to_path_buf())
            .until_acknowledged(&launch, "dropped StreamActivity")
            .await?;
        Ok(())
    }
}

/// A move of the clock that reaches a stream poll made just before it.
const STREAM_POLL: Duration = Duration::from_millis(200);

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_that_has_used_all_its_items_is_polled_for_credit_and_served_when_the_notification_is_lost()
-> Test {
    let mut upload = upload_whose_caller_sent(&["one", "two", "six", "ten"], false).await?;
    upload
        .cluster
        .until_exactly_instances_asleep(0, &upload.poll_label(), 1)
        .await?;

    upload.grants_with_the_notification_lost().await?;
    upload.cluster.advance_clock(STREAM_POLL).await?;
    let told = loop {
        match upload
            .call
            .next(ostrel_e2e::wait::GRACE)
            .await?
            .and_then(|frame| frame.frame)
        {
            Some(invoke_server_frame::Frame::Keepalive(_)) => {}
            other => break other,
        }
    };

    assert_eq!(
        told,
        Some(invoke_server_frame::Frame::Credits(Credits {
            items: GRANT_ITEMS,
            bytes: GRANT_BYTES
        })),
        "the poll of a caller that used all its credit read the grant"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_that_has_credit_left_in_items_and_fewer_bytes_than_its_largest_item_is_polled_for_credit_and_served_when_the_notification_is_lost()
-> Test {
    let mut upload = upload_whose_caller_sent(&["one", "two", "six"], false).await?;
    upload
        .cluster
        .until_exactly_instances_asleep(0, &upload.poll_label(), 1)
        .await?;

    upload.grants_with_the_notification_lost().await?;
    upload.cluster.advance_clock(STREAM_POLL).await?;
    let told = loop {
        match upload
            .call
            .next(ostrel_e2e::wait::GRACE)
            .await?
            .and_then(|frame| frame.frame)
        {
            Some(invoke_server_frame::Frame::Keepalive(_)) => {}
            other => break other,
        }
    };

    assert_eq!(
        told,
        Some(invoke_server_frame::Frame::Credits(Credits {
            items: GRANT_ITEMS,
            bytes: GRANT_BYTES
        })),
        "an item left and five bytes of twenty, under the op's largest item of ten: the poll read the grant"
    );
    Ok(())
}

/// A grant the Backend refused is granted again at the next poll of the Responder's node: the caller that waits for
/// it is told it then, where it would have waited for the idle timeout of the stream.
#[tokio::test(flavor = "multi_thread")]
async fn a_grant_the_backend_refused_a_responder_is_granted_again_at_the_next_poll_and_the_caller_that_waited_is_served()
-> Test {
    let mut upload = upload_whose_caller_sent(&["one", "two", "six", "ten"], false).await?;
    let interventions = Interventions::in_dir(upload.cluster.dir().to_path_buf());
    let launch = upload
        .cluster
        .nodes
        .get(1)
        .ok_or("the node of the Responder is no node")?
        .launch_token()
        .to_owned();
    upload
        .cluster
        .until_exactly_instances_asleep(
            1,
            &instance_label(STREAM_POLL_LABEL, &format!("{}/responder", upload.call_id)),
            1,
        )
        .await?;
    let failed = interventions.fail_next(&launch, "grant")?;
    let id = upload.call_id.to_string();

    upload
        .session
        .send(crate::session::frame(
            session_client_frame::Frame::StreamCredits(SessionCredits {
                r#ref: upload.invocation.r#ref.clone(),
                items: GRANT_ITEMS,
                bytes: GRANT_BYTES,
            }),
        ))
        .await?;
    interventions.until_acknowledged(&launch, &failed).await?;
    assert_eq!(
        upload.cluster.redis.call_field(&id, "s:up:gseq").await?,
        "4",
        "the Backend refused the grant and holds none of it"
    );

    upload.cluster.advance_clock(STREAM_POLL).await?;

    ostrel_e2e::wait::until(
        "the grant in the Backend",
        ostrel_e2e::wait::GRACE,
        || async {
            (upload
                .cluster
                .redis
                .call_field(&id, "s:up:gseq")
                .await
                .ok()?
                == (4 + GRANT_ITEMS).to_string())
            .then_some(())
        },
    )
    .await?;
    let told = loop {
        match upload
            .call
            .next(ostrel_e2e::wait::GRACE)
            .await?
            .and_then(|frame| frame.frame)
        {
            Some(invoke_server_frame::Frame::Keepalive(_)) => {}
            other => break other,
        }
    };
    assert_eq!(
        told,
        Some(invoke_server_frame::Frame::Credits(Credits {
            items: GRANT_ITEMS,
            bytes: GRANT_BYTES
        })),
        "the caller that waited for the grant was told it once it was granted again"
    );
    Ok(())
}
