//! The Redis server of a test cluster, in a container that goes when the value does.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::time::Duration;

use crate::node_records::{BranchRecord, branch_field, branch_record};
use crate::published_port::{Bounds, Unanswering, until_answers_ping};
use crate::registration_credits::{Registration, parse_number, registration_id, registration_key};
use crate::replication;
use crate::wait::{GRACE, Stalled, until};
use testcontainers::core::{ExecCommand, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt as _};

const PORT: u16 = 6379;
const READY: &str = "Ready to accept connections";

/// Why Redis did not start.
#[derive(Debug, thiserror::Error)]
pub enum RedisUnavailable {
    #[error("the end-to-end tests need Docker: start the daemon or mount its socket ({0})")]
    Docker(#[from] testcontainers::TestcontainersError),
    #[error("the server's address does not resolve: {0}")]
    Address(String),
    #[error(transparent)]
    Unanswering(#[from] Unanswering),
    #[error("the key {key} is of the type {kind}, which a scan of the keyspace does not read")]
    UnreadableType { key: String, kind: String },
    #[error("the server did not create the user {user}: it said `{reply}`")]
    UserRefused { user: String, reply: String },
}

/// The command that reads a key of a type, in full.
#[derive(Debug, PartialEq, Eq)]
enum KeyRead {
    Command(&'static str, &'static [&'static str]),
    /// Type `none`: the key expired or was deleted after the listing, and holds nothing to read.
    Vanished,
    Unreadable,
}

impl KeyRead {
    fn of(kind: &str) -> Self {
        match kind {
            "string" => Self::Command("GET", &[]),
            "hash" => Self::Command("HGETALL", &[]),
            "list" => Self::Command("LRANGE", &["0", "-1"]),
            "set" => Self::Command("SMEMBERS", &[]),
            "zset" => Self::Command("ZRANGE", &["0", "-1", "WITHSCORES"]),
            "stream" => Self::Command("XRANGE", &["-", "+"]),
            "none" => Self::Vanished,
            _ => Self::Unreadable,
        }
    }
}

/// Where a replica that gave up its primary points: nothing listens there.
const NOWHERE: [&str; 2] = ["127.0.0.1", "1"];

/// The key a replication marker is written to, outside the cluster's key prefix.
const MARKER_KEY: &str = "e2e:replicated";

/// How long Redis may hold a `WAIT` for its replica's acknowledgement before it answers what it has.
const WAIT_BOUND: Duration = Duration::from_millis(500);

/// Why a replica did not start, or did not do what a scenario asked of it.
#[derive(Debug, thiserror::Error)]
pub enum ReplicaFailure {
    #[error(transparent)]
    Redis(#[from] RedisUnavailable),
    #[error(transparent)]
    Docker(#[from] testcontainers::TestcontainersError),
    #[error("{}", .0.describe(&crate::wait::Alarms::default()))]
    Stalled(#[from] Stalled),
}

/// The server a cluster's nodes share.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Server {
    /// The oldest Redis the Backend supports.
    #[default]
    Redis,
    Valkey,
    /// The engine the benchmarks run on, which is the one of the AWS bench environment.
    Valkey8,
}

impl Server {
    fn image(self) -> (&'static str, &'static str) {
        match self {
            Self::Redis => ("redis", "7.0-alpine"),
            Self::Valkey => ("valkey/valkey", "7.2-alpine"),
            Self::Valkey8 => ("valkey/valkey", "8.0-alpine"),
        }
    }

    /// The image the server runs in, as `docker run` names it.
    #[must_use]
    pub fn image_reference(self) -> String {
        let (image, tag) = self.image();
        format!("{image}:{tag}")
    }

    fn binary(self) -> &'static str {
        match self {
            Self::Redis => "redis-server",
            Self::Valkey | Self::Valkey8 => "valkey-server",
        }
    }

    /// The command a container runs its server by: the server is a child of a shell that outlives it, so that
    /// killing the server leaves the container, and the address it holds, where they are.
    fn serving(self, arguments: &str) -> [String; 3] {
        [
            "sh".to_owned(),
            "-c".to_owned(),
            format!("{} {arguments}; exec sleep 86400", self.binary()),
        ]
    }

    fn cli(self) -> &'static str {
        match self {
            Self::Redis => "redis-cli",
            Self::Valkey | Self::Valkey8 => "valkey-cli",
        }
    }
}

/// The CPU and memory a Redis container may use, as a small managed instance has them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub cpus: u32,
    pub memory_bytes: i64,
}

/// The URL of the Redis in `container`, which the host reaches through its published port: given once the server
/// has answered `PING` there, so that a forwarder that opens the port late, or accepts and closes, is not the
/// server's failure. A failure removes `container`, which the caller holds.
async fn published_url(
    container: &ContainerAsync<GenericImage>,
    name: &str,
) -> Result<String, RedisUnavailable> {
    let host = container.get_host().await?;
    let port = container.get_host_port_ipv4(PORT).await?;
    until_answers_ping(name, &format!("{host}:{port}"), Bounds::READY).await?;
    Ok(format!("redis://{host}:{port}"))
}

/// The url of the user `user` with `password` at the server whose url is `url`, which has none.
fn url_of_user(url: &str, user: &str, password: &str) -> String {
    match url.split_once("://") {
        Some((scheme, address)) => format!("{scheme}://{user}:{password}@{address}"),
        None => url.to_owned(),
    }
}

/// Whether the server's reply to `ACL SETUSER` is its acceptance.
fn user_accepted(reply: &str) -> bool {
    reply.trim() == "OK"
}

/// A running Redis the nodes of one cluster share.
pub struct Redis {
    url: String,
    server: Server,
    container: ContainerAsync<GenericImage>,
}

impl Redis {
    /// The oldest Redis the Backend supports, started in Docker.
    pub async fn start() -> Result<Self, RedisUnavailable> {
        Self::start_of(Server::Redis).await
    }

    /// `server`, started in Docker.
    pub async fn start_of(server: Server) -> Result<Self, RedisUnavailable> {
        Self::start_limited(server, None).await
    }

    /// `server`, started in Docker with at most `limits` of the machine, when there are any.
    pub async fn start_limited(
        server: Server,
        limits: Option<Limits>,
    ) -> Result<Self, RedisUnavailable> {
        let (image, tag) = server.image();
        let name = crate::container_name::unique("redis");
        let container = GenericImage::new(image, tag)
            .with_exposed_port(PORT.tcp())
            .with_wait_for(WaitFor::message_on_stdout(READY))
            .with_container_name(&name)
            .with_cmd(server.serving(""))
            .with_host_config_modifier(move |host| {
                if let Some(Limits { cpus, memory_bytes }) = limits {
                    host.nano_cpus = Some(i64::from(cpus) * 1_000_000_000);
                    host.memory = Some(memory_bytes);
                    host.memory_swap = Some(memory_bytes);
                }
            })
            .start()
            .await?;
        let url = published_url(&container, &name).await?;
        Ok(Self {
            url,
            server,
            container,
        })
    }

    /// A user of this server with `password` and `rules` (the tokens of `ACL SETUSER` after the name, separated by
    /// spaces), answered as the url that logs in as it.
    pub async fn add_user(
        &self,
        user: &str,
        password: &str,
        rules: &str,
    ) -> Result<String, RedisUnavailable> {
        let password_rule = format!(">{password}");
        let mut command = vec![self.server.cli(), "ACL", "SETUSER", user, &password_rule];
        command.extend(rules.split_whitespace());
        let mut sent = self.container.exec(ExecCommand::new(command)).await?;
        let reply = String::from_utf8_lossy(&sent.stdout_to_vec().await?).into_owned();
        if !user_accepted(&reply) {
            return Err(RedisUnavailable::UserRefused {
                user: user.to_owned(),
                reply: reply.trim().to_owned(),
            });
        }
        Ok(url_of_user(&self.url, user, password))
    }

    /// A replica of this server, started in Docker and answering once its link to this server is up.
    pub async fn start_replica(&self, within: Duration) -> Result<Self, ReplicaFailure> {
        let name = crate::container_name::unique("redis-replica");
        let container = self.replica_container(&name).await?;
        let url = published_url(&container, &name).await?;
        let replica = Self {
            url,
            server: self.server,
            container,
        };
        until("the replica's link to its primary up", within, || async {
            let info = replica.info("replication").await.ok()?;
            replication::link_is_up(&info).then_some(())
        })
        .await?;
        Ok(replica)
    }

    async fn replica_container(
        &self,
        name: &str,
    ) -> Result<ContainerAsync<GenericImage>, testcontainers::TestcontainersError> {
        let primary = self.container.get_bridge_ip_address().await?.to_string();
        let (image, tag) = self.server.image();
        GenericImage::new(image, tag)
            .with_exposed_port(PORT.tcp())
            .with_wait_for(WaitFor::message_on_stdout(READY))
            .with_container_name(name)
            .with_cmd(self.server.serving(&format!("--replicaof {primary} 6379")))
            .start()
            .await
    }

    /// Answers once a write made now has reached the replica: a marker is written and `WAIT 1` sent on one
    /// connection, which Redis answers with the replicas that acknowledged the marker, and the replication stream
    /// is ordered, so every write before the marker has reached them too. `WAIT` alone is no such condition: a
    /// connection that wrote nothing is told that every replica has acknowledged.
    pub async fn until_replicated(&self, within: Duration) -> Result<(), ReplicaFailure> {
        until("a write acknowledged by the replica", within, || async {
            (self.acknowledged_replicas().await.ok()? == Some(1)).then_some(())
        })
        .await?;
        Ok(())
    }

    async fn acknowledged_replicas(&self) -> Result<Option<u64>, RedisUnavailable> {
        let commands = format!(
            "printf 'SET {MARKER_KEY} 1\\nWAIT 1 {}\\n' | {}",
            WAIT_BOUND.as_millis(),
            self.server.cli()
        );
        let mut waited = self
            .container
            .exec(ExecCommand::new(["sh", "-c", commands.as_str()]))
            .await?;
        let stdout = waited.stdout_to_vec().await?;
        Ok(replication::acknowledged(&String::from_utf8_lossy(&stdout)))
    }

    /// Whether the key written by [`Redis::until_replicated`] is here.
    pub async fn holds_marker(&self) -> Result<bool, RedisUnavailable> {
        Ok(self.keys(MARKER_KEY).await? == [MARKER_KEY])
    }

    /// Makes this replica give its primary up while it stays a replica: its link goes down and the primary has no
    /// replica left, and answers once both are so.
    pub async fn until_cut_off(
        &self,
        primary: &Self,
        within: Duration,
    ) -> Result<(), ReplicaFailure> {
        let [host, port] = NOWHERE;
        self.command(&["REPLICAOF", host, port]).await?;
        until("the replica's link down", within, || async {
            let info = self.info("replication").await.ok()?;
            (!replication::link_is_up(&info)).then_some(())
        })
        .await?;
        until("the primary without a replica", within, || async {
            let info = primary.info("replication").await.ok()?;
            (replication::connected_replicas(&info) == Some(0)).then_some(())
        })
        .await?;
        Ok(())
    }

    /// Makes this replica a primary, and answers once it says so.
    pub async fn promote(&self, within: Duration) -> Result<(), ReplicaFailure> {
        self.command(&["REPLICAOF", "NO", "ONE"]).await?;
        until("the replica a primary", within, || async {
            let info = self.info("replication").await.ok()?;
            replication::is_primary(&info).then_some(())
        })
        .await?;
        Ok(())
    }

    /// Answers once this server is a replica: a primary a Sentinel failed over has been reconfigured, with the
    /// connections of its clients closed in the same step.
    pub async fn until_a_replica(&self, within: Duration) -> Result<(), ReplicaFailure> {
        until("the old primary a replica", within, || async {
            let info = self.info("replication").await.ok()?;
            (!replication::is_primary(&info)).then_some(())
        })
        .await?;
        Ok(())
    }

    /// Kills the server's process at once, as a node that is gone, and answers once it accepts no command. The
    /// container stays, and holds its address: a stopped container gives the address up, and a container another
    /// test starts then takes it while a replica, a Sentinel or a node of this one still points there.
    pub async fn kill(&self) -> Result<(), ReplicaFailure> {
        let binary = self.server.binary();
        let mut killed = self
            .container
            .exec(ExecCommand::new(["pkill", "-9", binary]))
            .await?;
        killed.stdout_to_vec().await?;
        until("the killed server refusing commands", GRACE, || async {
            let mut pinged = self
                .container
                .exec(ExecCommand::new([self.server.cli(), "ping"]))
                .await
                .ok()?;
            let stdout = pinged.stdout_to_vec().await.ok()?;
            (!String::from_utf8_lossy(&stdout).contains("PONG")).then_some(())
        })
        .await?;
        Ok(())
    }

    /// The address nodes reach this server at.
    pub async fn socket_address(&self) -> Result<SocketAddr, RedisUnavailable> {
        let authority = self
            .url
            .strip_prefix("redis://")
            .ok_or_else(|| RedisUnavailable::Address(self.url.clone()))?;
        tokio::net::lookup_host(authority)
            .await
            .map_err(|error| RedisUnavailable::Address(error.to_string()))?
            .next()
            .ok_or_else(|| RedisUnavailable::Address(authority.to_owned()))
    }

    /// The address other containers reach this server at, which is what Sentinels name for it.
    pub async fn bridge_address(&self) -> Result<SocketAddr, RedisUnavailable> {
        Ok(SocketAddr::new(
            self.container.get_bridge_ip_address().await?,
            PORT,
        ))
    }

    async fn command(&self, arguments: &[&str]) -> Result<(), RedisUnavailable> {
        let mut command = vec![self.server.cli()];
        command.extend_from_slice(arguments);
        let mut sent = self.container.exec(ExecCommand::new(command)).await?;
        sent.stdout_to_vec().await?;
        Ok(())
    }

    /// What the container's cgroup says it may use: the CPU quota and period, then the memory limit.
    pub async fn cgroup_limits(&self) -> Result<String, RedisUnavailable> {
        let mut read = self
            .container
            .exec(ExecCommand::new([
                "cat",
                "/sys/fs/cgroup/cpu.max",
                "/sys/fs/cgroup/memory.max",
            ]))
            .await?;
        let stdout = read.stdout_to_vec().await?;
        Ok(String::from_utf8_lossy(&stdout)
            .replace('\n', " ")
            .trim()
            .to_owned())
    }

    /// The report of one section of the server's `INFO`, as the server prints it.
    pub async fn info(&self, section: &str) -> Result<String, RedisUnavailable> {
        let mut read = self
            .container
            .exec(ExecCommand::new([self.server.cli(), "info", section]))
            .await?;
        let stdout = read.stdout_to_vec().await?;
        Ok(String::from_utf8_lossy(&stdout).into_owned())
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn server(&self) -> Server {
        self.server
    }

    /// The keys that hold a call record or its result, which only an admitted call writes.
    pub async fn call_record_keys(&self) -> Result<Vec<String>, RedisUnavailable> {
        self.keys("*call:*").await
    }

    /// The ids of the nodes the cluster holds a record of: a node's record goes when its lease has run out and a
    /// sweep has passed.
    pub async fn node_ids(&self) -> Result<Vec<String>, RedisUnavailable> {
        Ok(crate::node_records::node_ids(&self.keys("*node:*").await?))
    }

    /// The action of each audit event the cluster keeps, in the order they were appended: none where the cluster
    /// has appended none.
    pub async fn audit_actions(&self) -> Result<Vec<String>, RedisUnavailable> {
        let keys = self.keys("*audit").await?;
        let [stream] = keys.as_slice() else {
            return Ok(Vec::new());
        };
        let mut read = self
            .container
            .exec(ExecCommand::new([
                self.server.cli(),
                "EVAL",
                "local actions = {} for _, entry in ipairs(redis.call('XRANGE', KEYS[1], '-', '+')) do \
                 for i = 1, #entry[2], 2 do if entry[2][i] == 'a' then actions[#actions + 1] = entry[2][i + 1] end end end \
                 return actions",
                "1",
                stream,
            ]))
            .await?;
        let stdout = read.stdout_to_vec().await?;
        Ok(String::from_utf8_lossy(&stdout)
            .lines()
            .map(str::to_owned)
            .collect())
    }

    /// Sets `key` to a value, so that a test has a key of its own to look for.
    pub async fn set_key(&self, key: &str) -> Result<(), RedisUnavailable> {
        self.command(&["SET", key, "held"]).await
    }

    /// The keys that match `pattern`, sorted, each once.
    pub async fn keys(&self, pattern: &str) -> Result<Vec<String>, RedisUnavailable> {
        let mut scanned = self
            .container
            .exec(ExecCommand::new([
                self.server.cli(),
                "--scan",
                "--pattern",
                pattern,
            ]))
            .await?;
        let stdout = scanned.stdout_to_vec().await?;
        let mut keys: Vec<String> = String::from_utf8_lossy(&stdout)
            .lines()
            .map(str::to_owned)
            .collect();
        keys.sort();
        // SCAN returns each key at least once, not exactly once: rehashing after a shrink repeats keys.
        keys.dedup();
        Ok(keys)
    }

    /// The channels that match `pattern` and have a subscriber now, sorted: a node's subscription to the channel
    /// of a call shows here once Redis has it.
    pub async fn subscribed_channels(
        &self,
        pattern: &str,
    ) -> Result<Vec<String>, RedisUnavailable> {
        let mut listed = self
            .container
            .exec(ExecCommand::new([
                self.server.cli(),
                "PUBSUB",
                "CHANNELS",
                pattern,
            ]))
            .await?;
        let stdout = listed.stdout_to_vec().await?;
        let mut channels: Vec<String> = String::from_utf8_lossy(&stdout)
            .lines()
            .map(str::to_owned)
            .collect();
        channels.sort();
        Ok(channels)
    }

    /// Publishes `payload` `times` times on the Redis channel `channel`, in one command, and answers once Redis
    /// has published them all: every subscriber was sent them by then.
    pub async fn publish_repeatedly(
        &self,
        channel: &str,
        payload: &str,
        times: u32,
    ) -> Result<(), RedisUnavailable> {
        let mut published = self
            .container
            .exec(ExecCommand::new([
                self.server.cli(),
                "EVAL",
                "for _ = 1, tonumber(ARGV[2]) do redis.call('PUBLISH', KEYS[1], ARGV[1]) end return 0",
                "1",
                channel,
                payload,
                &times.to_string(),
            ]))
            .await?;
        published.stdout_to_vec().await?;
        Ok(())
    }

    /// The names of the groups with a registration that serves `op`, which the cluster has not yet seen
    /// expire.
    pub async fn registered_groups(&self, op: &str) -> Result<Vec<String>, RedisUnavailable> {
        let mut entries = Vec::new();
        for key in self.keys(&format!("*members:{op}")).await? {
            let mut listed = self
                .container
                .exec(ExecCommand::new([
                    self.server.cli(),
                    "ZRANGE",
                    key.as_str(),
                    "0",
                    "-1",
                ]))
                .await?;
            let stdout = listed.stdout_to_vec().await?;
            entries.extend(String::from_utf8_lossy(&stdout).lines().map(str::to_owned));
        }
        Ok(crate::registered_groups::group_names(&entries))
    }

    /// The credits and the lease of each registration that serves `op`, which the cluster has not yet seen
    /// removed: what its responder held at the last heartbeat, which `members` then reports, and until when.
    pub async fn registrations(&self, op: &str) -> Result<Vec<Registration>, RedisUnavailable> {
        let mut registrations = Vec::new();
        for members_key in self.keys(&format!("*members:{op}")).await? {
            for entry in self.zset_entries(&members_key).await? {
                let Some(key) = registration_key(&members_key, op, &entry) else {
                    continue;
                };
                let credits = self.hget(&key, "advertised_credits").await?;
                let expires_at = self.hget(&key, "expires_at").await?;
                if let (Some(credits), Some(expires_at)) = (credits, expires_at) {
                    registrations.push(Registration {
                        credits,
                        expires_at,
                    });
                }
            }
        }
        Ok(registrations)
    }

    /// The ids of the registrations that serve `op`, which the cluster has not yet seen removed, sorted.
    pub async fn registered_ids(&self, op: &str) -> Result<Vec<String>, RedisUnavailable> {
        let mut ids = Vec::new();
        for members_key in self.keys(&format!("*members:{op}")).await? {
            for entry in self.zset_entries(&members_key).await? {
                if let Some(reg_id) = registration_id(&entry) {
                    ids.push(reg_id.to_owned());
                }
            }
        }
        ids.sort();
        Ok(ids)
    }

    /// The Sessions that hold the registrations serving `op`, as the Backend lists them now. A registration that
    /// lapsed and was bound again by a reconnecting responder is held by a Session this did not list before.
    pub async fn registered_sessions(
        &self,
        op: &str,
    ) -> Result<BTreeSet<String>, RedisUnavailable> {
        self.registered_sessions_of(op, |_group| true).await
    }

    /// As [`Redis::registered_sessions`], of the registrations of the groups `in_group` accepts.
    pub async fn registered_sessions_of(
        &self,
        op: &str,
        in_group: impl Fn(&str) -> bool + Send,
    ) -> Result<BTreeSet<String>, RedisUnavailable> {
        let mut sessions = BTreeSet::new();
        for members_key in self.keys(&format!("*members:{op}")).await? {
            for entry in self.zset_entries(&members_key).await? {
                if !crate::registration_credits::registration_group(&entry).is_some_and(&in_group) {
                    continue;
                }
                let Some(key) = registration_key(&members_key, op, &entry) else {
                    continue;
                };
                let session = self.hget_text(&key, "session").await?;
                if !session.trim().is_empty() {
                    sessions.insert(session.trim().to_owned());
                }
            }
        }
        Ok(sessions)
    }

    /// The ends of the leases of the attempts of the call `call_id`, as the Backend holds them now.
    pub async fn attempt_lease_ends(&self, call_id: &str) -> Result<Vec<u64>, RedisUnavailable> {
        let mut ends = Vec::new();
        for key in self.keys("*exp:AttemptLease").await? {
            let mut listed = self
                .container
                .exec(ExecCommand::new([
                    self.server.cli(),
                    "ZRANGE",
                    key.as_str(),
                    "0",
                    "-1",
                    "WITHSCORES",
                ]))
                .await?;
            let stdout = listed.stdout_to_vec().await?;
            let listing: Vec<String> = String::from_utf8_lossy(&stdout)
                .lines()
                .map(str::to_owned)
                .collect();
            ends.extend(crate::session_fence::lease_ends_of(call_id, &listing));
        }
        Ok(ends)
    }

    /// The record of the branch of `group` of the call `call_id`, as the Backend holds it now: nothing for a call
    /// or a branch it holds nothing of.
    pub async fn branch_record(
        &self,
        call_id: &str,
        group: &str,
    ) -> Result<Option<BranchRecord>, RedisUnavailable> {
        let keys = self.keys(&format!("*call:{call_id}")).await?;
        let [call] = keys.as_slice() else {
            return Ok(None);
        };
        let state = self.hget_text(call, &branch_field(group, "state")).await?;
        let attempt = self.hget_text(call, &branch_field(group, "begun")).await?;
        Ok(branch_record(&state, &attempt))
    }

    /// The text of `field` in the hash of the call `call_id` as the Backend holds it now: empty where the call or
    /// the field is absent.
    pub async fn call_field(&self, call_id: &str, field: &str) -> Result<String, RedisUnavailable> {
        let keys = self.keys(&format!("*call:{call_id}")).await?;
        let [call] = keys.as_slice() else {
            return Ok(String::new());
        };
        Ok(self.hget_text(call, field).await?.trim().to_owned())
    }

    /// Every field and value of the hash of the call `call_id` as the Backend holds it now, as bytes: empty
    /// where the call is absent. A scan for the plaintext of a protected field reads this.
    pub async fn call_dump(&self, call_id: &str) -> Result<Vec<u8>, RedisUnavailable> {
        let keys = self.keys(&format!("*call:{call_id}")).await?;
        let [call] = keys.as_slice() else {
            return Ok(Vec::new());
        };
        let mut read = self
            .container
            .exec(ExecCommand::new([self.server.cli(), "HGETALL", call]))
            .await?;
        Ok(read.stdout_to_vec().await?)
    }

    /// Every key of the keyspace with everything it holds, read by its type (the string, the fields and values of a
    /// hash, the members of a list, set or sorted set, the entries of a stream), as bytes. The plaintext of a
    /// protected field must be in none of it. A `DUMP` is not read: its payload is RDB-compressed, which can hide
    /// a marker that a typed read shows.
    pub async fn keyspace_dump(&self) -> Result<Vec<u8>, RedisUnavailable> {
        let mut dump = Vec::new();
        for key in self.keys("*").await? {
            dump.extend_from_slice(key.as_bytes());
            let kind = self.cli_output(["TYPE", &key]).await?;
            let kind = String::from_utf8_lossy(&kind).trim().to_owned();
            let (command, trailing) = match KeyRead::of(&kind) {
                KeyRead::Command(command, trailing) => (command, trailing),
                KeyRead::Vanished => continue,
                KeyRead::Unreadable => {
                    return Err(RedisUnavailable::UnreadableType { key, kind });
                }
            };
            let mut full = vec![command, key.as_str()];
            full.extend_from_slice(trailing);
            dump.extend(self.cli_output(full).await?);
        }
        Ok(dump)
    }

    async fn cli_output<'a>(
        &self,
        arguments: impl IntoIterator<Item = &'a str>,
    ) -> Result<Vec<u8>, RedisUnavailable> {
        let mut command = vec![self.server.cli()];
        command.extend(arguments);
        let mut read = self.container.exec(ExecCommand::new(command)).await?;
        Ok(read.stdout_to_vec().await?)
    }

    /// How many entries the channel `direction` (`up` or `down`) of the call `call_id` holds now: zero for a
    /// channel that holds none.
    pub async fn stream_entries(
        &self,
        call_id: &str,
        direction: &str,
    ) -> Result<u64, RedisUnavailable> {
        let keys = self.keys(&format!("*call:{call_id}:s:{direction}")).await?;
        let [channel] = keys.as_slice() else {
            return Ok(0);
        };
        let mut counted = self
            .container
            .exec(ExecCommand::new([self.server.cli(), "XLEN", channel]))
            .await?;
        let stdout = counted.stdout_to_vec().await?;
        Ok(parse_number(&String::from_utf8_lossy(&stdout)).unwrap_or(0))
    }

    /// Removes the `nth` entry (from 0) of the channel `direction` of the call `call_id` from the Backend, as a
    /// Backend that lost or trimmed it would, and answers whether there was one.
    pub async fn drop_stream_entry(
        &self,
        call_id: &str,
        direction: &str,
        nth: usize,
    ) -> Result<bool, RedisUnavailable> {
        let keys = self.keys(&format!("*call:{call_id}:s:{direction}")).await?;
        let [channel] = keys.as_slice() else {
            return Ok(false);
        };
        let count = (nth + 1).to_string();
        let mut listed = self
            .container
            .exec(ExecCommand::new([
                self.server.cli(),
                "XRANGE",
                channel,
                "-",
                "+",
                "COUNT",
                &count,
            ]))
            .await?;
        let stdout = listed.stdout_to_vec().await?;
        let text = String::from_utf8_lossy(&stdout).into_owned();
        let Some(id) = text
            .lines()
            .filter(|line| is_entry_id(line))
            .nth(nth)
            .map(str::to_owned)
        else {
            return Ok(false);
        };
        let mut deleted = self
            .container
            .exec(ExecCommand::new([self.server.cli(), "XDEL", channel, &id]))
            .await?;
        let stdout = deleted.stdout_to_vec().await?;
        Ok(parse_number(&String::from_utf8_lossy(&stdout)) == Some(1))
    }

    async fn hget_text(&self, key: &str, field: &str) -> Result<String, RedisUnavailable> {
        let mut read = self
            .container
            .exec(ExecCommand::new([self.server.cli(), "HGET", key, field]))
            .await?;
        let stdout = read.stdout_to_vec().await?;
        Ok(String::from_utf8_lossy(&stdout).into_owned())
    }

    async fn hget(&self, key: &str, field: &str) -> Result<Option<u64>, RedisUnavailable> {
        let mut read = self
            .container
            .exec(ExecCommand::new([self.server.cli(), "HGET", key, field]))
            .await?;
        let stdout = read.stdout_to_vec().await?;
        Ok(parse_number(&String::from_utf8_lossy(&stdout)))
    }

    async fn zset_entries(&self, key: &str) -> Result<Vec<String>, RedisUnavailable> {
        let mut listed = self
            .container
            .exec(ExecCommand::new([
                self.server.cli(),
                "ZRANGE",
                key,
                "0",
                "-1",
            ]))
            .await?;
        let stdout = listed.stdout_to_vec().await?;
        Ok(String::from_utf8_lossy(&stdout)
            .lines()
            .map(str::to_owned)
            .collect())
    }
}

/// Whether `line` is the id of a stream entry as `XRANGE` prints it: milliseconds and a sequence, `1700000000000-0`.
fn is_entry_id(line: &str) -> bool {
    line.split_once('-')
        .is_some_and(|(milliseconds, sequence)| {
            !milliseconds.is_empty()
                && !sequence.is_empty()
                && milliseconds.bytes().all(|byte| byte.is_ascii_digit())
                && sequence.bytes().all(|byte| byte.is_ascii_digit())
        })
}

#[cfg(test)]
#[path = "redis_test.rs"]
mod redis_test;
