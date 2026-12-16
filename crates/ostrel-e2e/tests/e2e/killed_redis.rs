//! A Redis the harness kills stays where it was: its container keeps the address, so that no container another
//! test starts takes it while a replica, a Sentinel or a node of this one still points at it.

use ostrel_e2e::redis::Redis;
use ostrel_e2e::wait::{GRACE, bounded};

use crate::support::Test;

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_redis_keeps_its_address_and_refuses_connections_on_it() -> Test {
    let redis = Redis::start().await?;
    let address = redis.bridge_address().await?;

    redis.kill().await?;

    assert_eq!(redis.bridge_address().await?, address);
    let connected = bounded(
        "a connection to the killed Redis answered",
        GRACE,
        tokio::net::TcpStream::connect(address),
    )
    .await?;
    let refused = connected.expect_err("the killed Redis accepts no connection");
    assert_eq!(refused.kind(), std::io::ErrorKind::ConnectionRefused);
    Ok(())
}
