//! A node that gives up its start leaves nothing of itself in the cluster.

use ostrel_e2e::node::StartError;
use ostrel_e2e::node_records::node_id_of;
use ostrel_e2e::ports::Ports;

use crate::support::{Test, cluster_serving_contracts};

#[tokio::test(flavor = "multi_thread")]
async fn a_node_that_cannot_bind_its_ops_port_exits_one_and_leaves_no_lease_in_the_cluster() -> Test
{
    let cluster = cluster_serving_contracts(1).await?;
    let survivor =
        node_id_of(&cluster.node(0).metrics().await?).ok_or("the survivor names no id")?;
    let held = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = held.local_addr()?.port();

    let started = cluster
        .try_node_on(Ports {
            data: 0,
            control: 0,
            ops: port,
        })
        .await;

    let Err(StartError::Exited { status, output }) = started else {
        return Err("a node on a port that is held started".into());
    };
    assert_eq!(status.code(), Some(1));
    assert!(
        output.contains(&format!("cannot bind 127.0.0.1:{port}")),
        "the node says which bind failed, after it took its lease: {output}"
    );
    assert_eq!(
        cluster.redis.node_ids().await?,
        [survivor],
        "the node that aborted its start is still in the cluster"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_that_cannot_bind_its_data_port_exits_one_and_leaves_no_lease_in_the_cluster() -> Test
{
    let cluster = cluster_serving_contracts(1).await?;
    let survivor =
        node_id_of(&cluster.node(0).metrics().await?).ok_or("the survivor names no id")?;
    let held = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = held.local_addr()?.port();

    let started = cluster
        .try_node_on(Ports {
            data: port,
            control: 0,
            ops: 0,
        })
        .await;

    let Err(StartError::Exited { status, output }) = started else {
        return Err("a node on a port that is held started".into());
    };
    assert_eq!(status.code(), Some(1));
    assert!(
        output.contains(&format!("cannot bind 127.0.0.1:{port}")),
        "{output}"
    );
    assert_eq!(cluster.redis.node_ids().await?, [survivor]);
    Ok(())
}
