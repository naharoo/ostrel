//! Three Redis Sentinels that watch a primary and its replica, for the scenarios that lose the primary and leave
//! the finding of the new one to the nodes.

use std::net::SocketAddr;
use std::time::Duration;

use testcontainers::core::{ExecCommand, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt as _};

use crate::redis::{Redis, RedisUnavailable, ReplicaFailure};
use crate::wait::until;

/// The name the Sentinels know the primary by.
pub const MASTER_NAME: &str = "ostrel-e2e";

const PORT: u16 = 26379;
const SENTINELS: usize = 3;
const QUORUM: u32 = 2;

/// How long a Sentinel waits for a server's answer before it says the server is down: the shortest a Sentinel
/// that pings once a second, as one does at this value, can tell a lost server from a late answer.
const DOWN_AFTER: Duration = Duration::from_millis(1000);
const FAILOVER_TIMEOUT: Duration = Duration::from_millis(3000);
const READY: &str = "Sentinel ID is";

/// The config a Sentinel starts with to watch `primary`.
fn config(primary: SocketAddr) -> String {
    format!(
        "port {PORT}\n\
         sentinel monitor {MASTER_NAME} {} {} {QUORUM}\n\
         sentinel down-after-milliseconds {MASTER_NAME} {}\n\
         sentinel failover-timeout {MASTER_NAME} {}\n\
         sentinel parallel-syncs {MASTER_NAME} 1\n",
        primary.ip(),
        primary.port(),
        DOWN_AFTER.as_millis(),
        FAILOVER_TIMEOUT.as_millis(),
    )
}

/// The address `SENTINEL get-master-addr-by-name` printed: its two lines, the IP and the port.
fn primary_address(printed: &str) -> Option<SocketAddr> {
    let mut lines = printed.lines().map(str::trim);
    let ip = lines.next()?.parse().ok()?;
    let port = lines.next()?.parse().ok()?;
    Some(SocketAddr::new(ip, port))
}

/// The line after the line `name` in what `SENTINEL master` printed, which prints each field's name and value on
/// lines of their own.
fn master_field<'a>(printed: &'a str, name: &str) -> Option<&'a str> {
    let mut lines = printed.lines().map(str::trim);
    lines.find(|line| *line == name)?;
    lines.next()
}

/// Whether what `SENTINEL FAILOVER` printed says the Sentinel began the failover.
fn failover_began(printed: &str) -> bool {
    printed.trim() == "OK"
}

/// Whether the Sentinel that printed `printed` for `SENTINEL master` knows a replica to promote and both other
/// Sentinels, and sees the primary up.
fn names_a_working_cluster(printed: &str) -> bool {
    let count = |name| master_field(printed, name).and_then(|value| value.parse::<usize>().ok());
    count("num-slaves").is_some_and(|replicas| replicas >= 1)
        && count("num-other-sentinels") == Some(SENTINELS - 1)
        && master_field(printed, "flags") == Some("master")
}

/// Three Sentinels over one primary, started in Docker, each answering once it has found the replica and the other
/// two.
pub struct Sentinels {
    containers: Vec<ContainerAsync<GenericImage>>,
    addresses: Vec<SocketAddr>,
}

impl Sentinels {
    /// Starts the Sentinels over `primary`, which has a replica, and answers once every one of them knows it.
    pub async fn start(primary: &Redis, within: Duration) -> Result<Self, ReplicaFailure> {
        let watched = primary.bridge_address().await?;
        let script = format!(
            "printf '{}' > /tmp/sentinel.conf && exec redis-sentinel /tmp/sentinel.conf",
            config(watched).replace('\n', "\\n")
        );
        let mut containers = Vec::new();
        let mut addresses = Vec::new();
        for _ in 0..SENTINELS {
            let container = GenericImage::new("redis", "7.0-alpine")
                .with_exposed_port(PORT.tcp())
                .with_wait_for(WaitFor::message_on_stdout(READY))
                .with_container_name(crate::container_name::unique("sentinel"))
                .with_cmd(["sh", "-c", script.as_str()])
                .start()
                .await?;
            let ip = container.get_bridge_ip_address().await?;
            addresses.push(SocketAddr::new(ip, PORT));
            containers.push(container);
        }
        let sentinels = Self {
            containers,
            addresses,
        };
        until("every Sentinel knowing the cluster", within, || async {
            sentinels.all_know_the_cluster().await.then_some(())
        })
        .await?;
        Ok(sentinels)
    }

    /// Where the Sentinels are, as `host:port`, for a node's config.
    pub fn nodes(&self) -> Vec<String> {
        self.addresses.iter().map(ToString::to_string).collect()
    }

    /// Has the Sentinels fail the primary over while it is up, as an operator's `SENTINEL FAILOVER` does, and answers
    /// once the first Sentinel has begun.
    pub async fn start_failover(&self) -> Result<(), ReplicaFailure> {
        let printed = self.ask(0, &["sentinel", "failover", MASTER_NAME]).await?;
        if failover_began(&printed) {
            Ok(())
        } else {
            Err(RedisUnavailable::Address(format!(
                "the Sentinel answered the failover {printed:?}"
            ))
            .into())
        }
    }

    /// Answers once every Sentinel names `primary` as the primary.
    pub async fn until_primary_is(
        &self,
        primary: SocketAddr,
        within: Duration,
    ) -> Result<(), ReplicaFailure> {
        until("every Sentinel naming the new primary", within, || async {
            let mut named = Vec::new();
            for index in 0..self.containers.len() {
                named.push(self.primary_named_by(index).await.ok()?);
            }
            named
                .iter()
                .all(|named| *named == Some(primary))
                .then_some(())
        })
        .await?;
        Ok(())
    }

    async fn all_know_the_cluster(&self) -> bool {
        for index in 0..self.containers.len() {
            match self.ask(index, &["sentinel", "master", MASTER_NAME]).await {
                Ok(printed) if names_a_working_cluster(&printed) => {}
                _ => return false,
            }
        }
        true
    }

    async fn primary_named_by(&self, index: usize) -> Result<Option<SocketAddr>, RedisUnavailable> {
        let printed = self
            .ask(index, &["sentinel", "get-master-addr-by-name", MASTER_NAME])
            .await?;
        Ok(primary_address(&printed))
    }

    async fn ask(&self, index: usize, arguments: &[&str]) -> Result<String, RedisUnavailable> {
        let container = self
            .containers
            .get(index)
            .ok_or_else(|| RedisUnavailable::Address(format!("Sentinel {index}")))?;
        let port = PORT.to_string();
        let mut command = vec!["redis-cli", "-p", port.as_str()];
        command.extend_from_slice(arguments);
        let mut asked = container.exec(ExecCommand::new(command)).await?;
        let stdout = asked.stdout_to_vec().await?;
        Ok(String::from_utf8_lossy(&stdout).into_owned())
    }
}

#[cfg(test)]
#[path = "sentinel_test.rs"]
mod sentinel_test;
