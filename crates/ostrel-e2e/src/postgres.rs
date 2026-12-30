//! The Postgres server of a test cluster, and the `PgBouncer` that may stand in front of it, in containers that go
//! when the values do, and the cluster whose nodes share them.

use std::num::NonZeroU32;
use std::sync::Arc;

use ostrel_backend_postgres::{PostgresBackend, PostgresSettings, SchemaName};
use testcontainers::core::{ExecCommand, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, ContainerRequest, GenericImage, ImageExt as _};

use crate::cluster::{ClusterError, ClusterOptions, Deployment, Migration};
use crate::node_config::{BackendChoice, PostgresSection};
use crate::redis::Limits;
use crate::wait::{GRACE, Stalled, until};

const PORT: u16 = 5432;
const SERVER: (&str, &str) = ("postgres", "18-alpine");
/// The release the `PgBouncer` of the conformance variants is pinned to.
const PGBOUNCER: (&str, &str) = ("edoburu/pgbouncer", "v1.25.1-p0");
const PASSWORD: &str = "ostrel-e2e";
const SERVER_READY: &str = "database system is ready to accept connections";
const BOUNCER_READY: &str = "process up";
/// Server sessions `PgBouncer` keeps for the nodes of a cluster: enough for the connections of every node's pool
/// to take turns.
const BOUNCER_POOL_SIZE: u32 = 16;

/// Why Postgres, or the pooler in front of it, did not start.
#[derive(Debug, thiserror::Error)]
pub enum PostgresUnavailable {
    #[error("the end-to-end tests need Docker: start the daemon or mount its socket ({0})")]
    Docker(#[from] testcontainers::TestcontainersError),
    #[error(transparent)]
    Stalled(#[from] Stalled),
    #[error("`{command}` in the server's container failed: {detail}")]
    Command { command: String, detail: String },
}

/// Where the server reads its configuration file when a stack is given one.
pub const CONFIG_PATH: &str = "/etc/postgresql/bench.conf";

/// Whether a commit waits for its record to reach disk.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Durability {
    /// `synchronous_commit` as the server defaults it: a commit is acknowledged once it is flushed.
    #[default]
    Durable,
    /// `synchronous_commit = off`: a commit is acknowledged before its flush, and a crash may lose the last of them.
    Asynchronous,
}

/// What a stack's server is started with beyond the image's own defaults.
#[derive(Debug, Clone, Default)]
pub struct ServerSettings {
    /// The CPU and memory the server's container may use.
    pub limits: Option<Limits>,
    /// The text of a `postgresql.conf` the server reads instead of the one the image writes.
    pub config: Option<String>,
    pub durability: Durability,
}

/// The command the server's container runs: the options come after the config file, so that they win over it.
fn server_command(settings: &ServerSettings) -> Vec<String> {
    let mut command = vec!["postgres".to_owned()];
    if settings.config.is_some() {
        command.extend(["-c".to_owned(), format!("config_file={CONFIG_PATH}")]);
    }
    if settings.durability == Durability::Asynchronous {
        command.extend(["-c".to_owned(), "synchronous_commit=off".to_owned()]);
    }
    command
}

/// The standbys the primary lists, as `state|sync_state` rows.
const STREAMING: &str = "SELECT state || '|' || sync_state FROM pg_stat_replication";

const WAL_WRITER_PID: &str = "SELECT pid FROM pg_stat_activity WHERE backend_type = 'walwriter'";

/// The process id the answer to [`WAL_WRITER_PID`] names.
fn writer_pid_of(answer: &str) -> Option<u32> {
    answer.trim().parse().ok()
}

/// The microseconds of CPU the `usage_usec` line of a cgroup's `cpu.stat` says were used.
fn usage_micros_of(cpu_stat: &str) -> Option<u64> {
    cpu_stat
        .lines()
        .find_map(|line| line.strip_prefix("usage_usec "))
        .and_then(|micros| micros.trim().parse().ok())
}

/// The container request of a server started as `settings` say: its command, the CPU and memory it may use, and the
/// config file it is given.
fn server_request(name: &str, settings: ServerSettings) -> ContainerRequest<GenericImage> {
    let limits = settings.limits;
    let mut request = GenericImage::new(SERVER.0, SERVER.1)
        .with_exposed_port(PORT.tcp())
        .with_wait_for(WaitFor::message_on_stderr(SERVER_READY))
        .with_env_var("POSTGRES_PASSWORD", PASSWORD)
        .with_container_name(name)
        .with_cmd(server_command(&settings))
        .with_host_config_modifier(move |host| {
            if let Some(Limits { cpus, memory_bytes }) = limits {
                host.nano_cpus = Some(i64::from(cpus) * 1_000_000_000);
                host.memory = Some(memory_bytes);
                host.memory_swap = Some(memory_bytes);
            }
        });
    if let Some(config) = settings.config {
        request = request.with_copy_to(CONFIG_PATH, config.into_bytes());
    }
    request
}

/// When a commit of the primary is acknowledged, for a stack that has a standby.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replication {
    /// A commit is acknowledged once the primary flushed it: the standby gets it later, or never.
    Asynchronous,
    /// `synchronous_standby_names = '*'`: a commit waits until the standby has flushed its record, and waits
    /// for as long as no standby is connected.
    Synchronous,
}

impl Replication {
    /// The row of `pg_stat_replication` the primary shows once its standby is connected as this mode needs.
    fn expected_row(self) -> &'static str {
        match self {
            Self::Asynchronous => "streaming|async",
            Self::Synchronous => "streaming|sync",
        }
    }
}

/// Keeps a container up when its server is killed, so that the address Docker published for it stays held.
const KEEP_THE_CONTAINER: &str = "; exec tail -f /dev/null";
/// The line that lets the standby's replication connection in: the image's own rules cover no `replication`
/// database.
const REPLICATION_RULE: &str =
    "echo 'host replication all all scram-sha-256' >> \"$PGDATA/pg_hba.conf\"\n";
const REPLICATION_RULE_PATH: &str = "/docker-entrypoint-initdb.d/replication.sh";
const STANDBY_READY: &str = "database system is ready to accept read-only connections";

/// What the primary's container runs: the image's entrypoint, as a child of a shell that outlives it.
fn primary_script(replication: Replication) -> String {
    let synchronous = if replication == Replication::Synchronous {
        " -c 'synchronous_standby_names=*'"
    } else {
        ""
    };
    format!("docker-entrypoint.sh postgres{synchronous}{KEEP_THE_CONTAINER}")
}

/// What the standby's container runs: a base backup of the primary at `primary_address`, a connection to stream
/// from it, and the server, as a child of a shell that outlives it.
fn standby_script(primary_address: &str) -> String {
    format!(
        "set -e; mkdir -p \"$PGDATA\"; chown postgres:postgres \"$PGDATA\"; chmod 700 \"$PGDATA\"; \
         gosu postgres pg_basebackup -h {primary_address} -U postgres -D \"$PGDATA\" -R -X stream -c fast; \
         echo \"primary_conninfo = 'host={primary_address} port={PORT} user=postgres password={PASSWORD}'\" >> \"$PGDATA/postgresql.auto.conf\"; \
         set +e; gosu postgres postgres{KEEP_THE_CONTAINER}"
    )
}

/// The URL that lists every host, in order, and takes the one that accepts writes.
fn multi_host_url(hosts: &[(String, u16)]) -> String {
    let authorities: Vec<String> = hosts
        .iter()
        .map(|(host, port)| format!("{host}:{port}"))
        .collect();
    format!(
        "postgres://postgres:{PASSWORD}@{}/postgres?target_session_attrs=read-write",
        authorities.join(",")
    )
}

/// What a boolean query printed through `psql -At`.
fn is_true(answer: &str) -> bool {
    answer.trim() == "t"
}

/// How the nodes reach the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Straight to the server, which listens for notices on the connections commands use.
    Direct,
    /// Through `PgBouncer` in transaction pooling, with notifications off: the polling-only deployment.
    PgBouncer,
    /// Through `PgBouncer` for commands, and straight to the server for the connections that listen.
    PgBouncerWithDirectListenUrl,
}

struct Container {
    url: String,
    container: ContainerAsync<GenericImage>,
}

/// The standby of a stack that has one, and what the nodes are given to find whichever of the two is the primary.
struct Standby {
    server: Container,
    nodes_url: String,
}

/// The server and whatever stands between it and the nodes.
pub struct PostgresStack {
    route: Route,
    server: Container,
    bouncer: Option<Container>,
    standby: Option<Standby>,
}

impl PostgresStack {
    /// Starts a server that has answered a connection, and the `PgBouncer` that `route` names, which has too.
    pub async fn start(route: Route) -> Result<Arc<Self>, PostgresUnavailable> {
        Self::start_with(route, ServerSettings::default()).await
    }

    /// As [`PostgresStack::start`], with a server started as `settings` say.
    pub async fn start_with(
        route: Route,
        settings: ServerSettings,
    ) -> Result<Arc<Self>, PostgresUnavailable> {
        let name = crate::container_name::unique("postgres");
        let container = server_request(&name, settings).start().await?;
        let host = container.get_host().await?;
        let port = container.get_host_port_ipv4(PORT).await?;
        let url = format!("postgres://postgres:{PASSWORD}@{host}:{port}/postgres");
        until_it_answers(&url).await?;
        let bouncer = if route == Route::Direct {
            None
        } else {
            let bridge = container.get_bridge_ip_address().await?;
            Some(start_bouncer(&bridge.to_string()).await?)
        };
        Ok(Arc::new(Self {
            route,
            server: Container { url, container },
            bouncer,
            standby: None,
        }))
    }

    /// Starts a primary and a standby that streams from it, reached by the nodes through one URL that lists both
    /// and takes the one that accepts writes. Answers once the standby is connected to the primary and, where
    /// `replication` is synchronous, is the one the primary waits for.
    ///
    /// # Errors
    ///
    /// When a container does not start or answer, or the standby does not connect within the grace.
    pub async fn start_with_standby(
        replication: Replication,
    ) -> Result<Arc<Self>, PostgresUnavailable> {
        let name = crate::container_name::unique("postgres-primary");
        let container = GenericImage::new(SERVER.0, SERVER.1)
            .with_entrypoint("sh")
            .with_exposed_port(PORT.tcp())
            .with_wait_for(WaitFor::message_on_stderr(SERVER_READY))
            .with_env_var("POSTGRES_PASSWORD", PASSWORD)
            .with_container_name(name)
            .with_copy_to(REPLICATION_RULE_PATH, REPLICATION_RULE.as_bytes().to_vec())
            .with_cmd(["-c".to_owned(), primary_script(replication)])
            .start()
            .await?;
        let host = container.get_host().await?;
        let port = container.get_host_port_ipv4(PORT).await?;
        let url = format!("postgres://postgres:{PASSWORD}@{host}:{port}/postgres");
        until_it_answers(&url).await?;
        let bridge = container.get_bridge_ip_address().await?;

        let standby_name = crate::container_name::unique("postgres-standby");
        let standby = GenericImage::new(SERVER.0, SERVER.1)
            .with_entrypoint("sh")
            .with_exposed_port(PORT.tcp())
            .with_wait_for(WaitFor::message_on_stderr(STANDBY_READY))
            .with_env_var("PGPASSWORD", PASSWORD)
            .with_container_name(standby_name)
            .with_cmd(["-c".to_owned(), standby_script(&bridge.to_string())])
            .start()
            .await?;
        let standby_host = standby.get_host().await?;
        let standby_port = standby.get_host_port_ipv4(PORT).await?;
        let nodes_url = multi_host_url(&[
            (host.to_string(), port),
            (standby_host.to_string(), standby_port),
        ]);
        let standby_url =
            format!("postgres://postgres:{PASSWORD}@{standby_host}:{standby_port}/postgres");
        let stack = Self {
            route: Route::Direct,
            server: Container { url, container },
            bouncer: None,
            standby: Some(Standby {
                server: Container {
                    url: standby_url,
                    container: standby,
                },
                nodes_url,
            }),
        };
        until(
            "the standby streaming from the primary",
            GRACE * 3,
            || async {
                let rows = stack.sql(STREAMING).await.ok()?;
                let streaming = rows.lines().any(|row| row == replication.expected_row());
                streaming.then_some(())
            },
        )
        .await?;
        Ok(Arc::new(stack))
    }

    fn standby_server(&self) -> Result<&Standby, PostgresUnavailable> {
        self.standby
            .as_ref()
            .ok_or_else(|| PostgresUnavailable::Command {
                command: "the standby".to_owned(),
                detail: "the stack has no standby".to_owned(),
            })
    }

    /// What `psql` printed for `statement` run on the standby, which is the primary once it was promoted.
    ///
    /// # Errors
    ///
    /// When the stack has no standby, or as [`PostgresStack::sql`].
    pub async fn standby_sql(&self, statement: &str) -> Result<String, PostgresUnavailable> {
        run_in(
            &self.standby_server()?.server.container,
            &[
                "psql", "-U", "postgres", "-d", "postgres", "-At", "-F", "|", "-c", statement,
            ],
        )
        .await
    }

    /// Answers once the standby has received every write the primary had made when this was called, which is the
    /// condition that a call whose writes preceded it is a call that survives the loss of the primary.
    ///
    /// # Errors
    ///
    /// When the standby has not received them within `within`.
    pub async fn until_the_standby_has_the_writes_so_far(
        &self,
        within: std::time::Duration,
    ) -> Result<(), PostgresUnavailable> {
        let reached = self
            .sql("SELECT pg_current_wal_lsn()")
            .await?
            .trim()
            .to_owned();
        until(
            "the standby receiving what the primary wrote",
            within,
            || async {
                let answer = self
                    .standby_sql(&format!(
                        "SELECT pg_last_wal_receive_lsn() >= '{reached}'::pg_lsn"
                    ))
                    .await
                    .ok()?;
                is_true(&answer).then_some(())
            },
        )
        .await?;
        Ok(())
    }

    /// Ends the standby's link to the primary, as a partition does, and answers once the primary lists no standby:
    /// what the primary writes from now on is not replicated.
    ///
    /// # Errors
    ///
    /// When the standby cannot be asked, or the primary still lists it after the grace.
    pub async fn cut_the_standby_off(&self) -> Result<(), PostgresUnavailable> {
        self.standby_sql("ALTER SYSTEM SET primary_conninfo = ''")
            .await?;
        self.standby_sql("SELECT pg_reload_conf()").await?;
        until("the primary listing no standby", GRACE * 3, || async {
            let rows = self
                .sql("SELECT count(*) FROM pg_stat_replication")
                .await
                .ok()?;
            (rows.trim() == "0").then_some(())
        })
        .await?;
        Ok(())
    }

    /// Answers once a session of the primary has written to `relation` and waits for a standby to confirm its
    /// commit, which a write made while no standby is connected, on a synchronous primary, does. Such a commit
    /// still holds its locks, and shows nothing of its rows to other sessions.
    ///
    /// # Errors
    ///
    /// When no such session waits within `within`.
    pub async fn until_a_write_to_a_relation_waits_for_the_standby(
        &self,
        relation: &str,
        within: std::time::Duration,
    ) -> Result<(), PostgresUnavailable> {
        let statement = format!(
            "SELECT count(*) FROM pg_locks lock JOIN pg_stat_activity session USING (pid) \
             WHERE session.wait_event = 'SyncRep' AND lock.locktype = 'relation' AND lock.granted \
             AND lock.mode = 'RowExclusiveLock' AND lock.relation = '{}'::regclass",
            relation.replace('\'', "''")
        );
        until("a write waiting for the standby", within, || async {
            let rows = self.sql(&statement).await.ok()?;
            (rows.trim().parse::<u64>().ok()? > 0).then_some(())
        })
        .await?;
        Ok(())
    }

    /// Kills the primary's server with `SIGKILL`, as a server that crashed: the kernel closes its sockets, so the
    /// nodes see the loss at once (a host that vanished would leave them waiting out `command_timeout`). Answers
    /// once it refuses sessions. The container stays and holds its address, so that nothing else takes it while a node still points there.
    ///
    /// # Errors
    ///
    /// When the server cannot be killed or still answers after the grace.
    pub async fn lose_the_primary(&self) -> Result<(), PostgresUnavailable> {
        self.in_server(&["pkill", "-9", "postgres"]).await?;
        until("the killed primary refusing sessions", GRACE, || async {
            self.in_server(&["pg_isready", "-U", "postgres"])
                .await
                .is_err()
                .then_some(())
        })
        .await?;
        Ok(())
    }

    /// Promotes the standby and answers once it accepts writes.
    ///
    /// # Errors
    ///
    /// When the standby cannot be asked or is still in recovery after the grace.
    pub async fn promote_the_standby(&self) -> Result<(), PostgresUnavailable> {
        self.standby_sql("SELECT pg_promote(true, 60)").await?;
        until("the standby out of recovery", GRACE * 3, || async {
            let answer = self
                .standby_sql("SELECT NOT pg_is_in_recovery()")
                .await
                .ok()?;
            is_true(&answer).then_some(())
        })
        .await?;
        Ok(())
    }

    /// Where an administrator reaches the server, never through a pooler.
    pub fn direct_url(&self) -> &str {
        &self.server.url
    }

    /// What `psql` printed for `statement` run by the server's superuser over the container's own socket, one row
    /// to a line and the columns of a row apart by `|`, never through a pooler.
    ///
    /// # Errors
    ///
    /// When the container cannot be asked, or `psql` ended with an error, which the error carries.
    pub async fn sql(&self, statement: &str) -> Result<String, PostgresUnavailable> {
        self.in_server(&[
            "psql", "-U", "postgres", "-d", "postgres", "-At", "-F", "|", "-c", statement,
        ])
        .await
    }

    /// Kills the server's WAL writer with `SIGKILL`, which makes the postmaster end every session and recover the
    /// database in place, as a server that crashed and restarted does, under the address it had. Answers once a new
    /// WAL writer runs, which the server starts only after recovery, when it accepts sessions again.
    ///
    /// # Errors
    ///
    /// When the server cannot be asked, has no WAL writer, or does not recover within the grace.
    pub async fn crash(&self) -> Result<(), PostgresUnavailable> {
        let killed = writer_pid_of(&self.sql(WAL_WRITER_PID).await?).ok_or_else(|| {
            PostgresUnavailable::Command {
                command: WAL_WRITER_PID.to_owned(),
                detail: "the server has no WAL writer".to_owned(),
            }
        })?;
        self.in_server(&["sh", "-c", &format!("kill -9 {killed}")])
            .await?;
        until(
            "the server recovered with a new WAL writer",
            GRACE * 3,
            || async {
                let now = writer_pid_of(&self.sql(WAL_WRITER_PID).await.ok()?)?;
                (now != killed).then_some(())
            },
        )
        .await?;
        Ok(())
    }

    /// What the server's container may use by its cgroup: the CPU quota and period, then the memory limit.
    ///
    /// # Errors
    ///
    /// When the container cannot be asked or has no cgroup files.
    pub async fn cgroup_limits(&self) -> Result<String, PostgresUnavailable> {
        let report = self
            .in_server(&["cat", "/sys/fs/cgroup/cpu.max", "/sys/fs/cgroup/memory.max"])
            .await?;
        Ok(report.replace('\n', " ").trim().to_owned())
    }

    /// The microseconds of CPU every process of the server's container has used since it started.
    ///
    /// # Errors
    ///
    /// When the container cannot be asked, or its `cpu.stat` has no usage line.
    pub async fn cgroup_cpu_micros(&self) -> Result<u64, PostgresUnavailable> {
        let stat = self.in_server(&["cat", "/sys/fs/cgroup/cpu.stat"]).await?;
        usage_micros_of(&stat).ok_or_else(|| PostgresUnavailable::Command {
            command: "cat /sys/fs/cgroup/cpu.stat".to_owned(),
            detail: format!("no usage_usec line in {stat:?}"),
        })
    }

    async fn in_server(&self, command: &[&str]) -> Result<String, PostgresUnavailable> {
        run_in(&self.server.container, command).await
    }

    /// Where the nodes send their commands.
    pub fn node_url(&self) -> &str {
        if let Some(standby) = &self.standby {
            return &standby.nodes_url;
        }
        self.bouncer
            .as_ref()
            .map_or(&self.server.url, |bouncer| &bouncer.url)
    }

    /// The `backend.postgres` section of a deployment in a schema of its own, as the route needs it: polling-only
    /// behind `PgBouncer`, listening straight at the server where the route says so. A deployment's tag is a hash
    /// of its schema name, so deployments that share a database never share a schema.
    pub fn section(&self) -> PostgresSection {
        let schema = format!("e2e_{}", uuid::Uuid::now_v7().simple());
        let section = PostgresSection::in_schema(&schema);
        match self.route {
            Route::Direct => section,
            Route::PgBouncer => PostgresSection {
                notifications: false,
                ..section
            },
            Route::PgBouncerWithDirectListenUrl => PostgresSection {
                listen_url: Some(self.server.url.clone()),
                ..section
            },
        }
    }
}

async fn run_in(
    container: &ContainerAsync<GenericImage>,
    command: &[&str],
) -> Result<String, PostgresUnavailable> {
    let failed = |detail: String| PostgresUnavailable::Command {
        command: command.join(" "),
        detail,
    };
    let mut ran = container
        .exec(ExecCommand::new(command.iter().copied()))
        .await?;
    let stdout = ran.stdout_to_vec().await?;
    let stderr = ran.stderr_to_vec().await?;
    match ran.exit_code().await? {
        Some(0) => Ok(String::from_utf8_lossy(&stdout).into_owned()),
        Some(code) => Err(failed(format!(
            "exit code {code}: {}",
            String::from_utf8_lossy(&stderr).trim()
        ))),
        None => Err(failed("it did not end".to_owned())),
    }
}

async fn start_bouncer(server_address: &str) -> Result<Container, PostgresUnavailable> {
    let name = crate::container_name::unique("pgbouncer");
    let container = GenericImage::new(PGBOUNCER.0, PGBOUNCER.1)
        .with_exposed_port(PORT.tcp())
        .with_wait_for(WaitFor::message_on_stderr(BOUNCER_READY))
        .with_env_var(
            "DATABASE_URL",
            format!("postgres://postgres:{PASSWORD}@{server_address}:{PORT}"),
        )
        .with_env_var("AUTH_TYPE", "scram-sha-256")
        .with_env_var("POOL_MODE", "transaction")
        .with_env_var("MAX_PREPARED_STATEMENTS", "200")
        .with_env_var("MAX_CLIENT_CONN", "400")
        .with_env_var("DEFAULT_POOL_SIZE", BOUNCER_POOL_SIZE.to_string())
        .with_container_name(&name)
        .start()
        .await?;
    let host = container.get_host().await?;
    let port = container.get_host_port_ipv4(PORT).await?;
    let url = format!("postgres://postgres:{PASSWORD}@{host}:{port}/postgres");
    until_it_answers(&url).await?;
    Ok(Container { url, container })
}

/// A service that said it is ready is taken as accepting once the adapter has connected to it and read its
/// version: the ready line of the server's image is logged by its init server too, and a published port opens
/// before the service behind it answers.
async fn until_it_answers(url: &str) -> Result<(), PostgresUnavailable> {
    until("Postgres answering a connection", GRACE * 3, || async {
        let settings = PostgresSettings::new(
            url,
            None,
            SchemaName::new("e2e_probe").ok()?,
            NonZeroU32::MIN,
            GRACE,
        )
        .ok()?;
        PostgresBackend::connect_for_migration(settings)
            .await
            .ok()
            .map(drop)
    })
    .await?;
    Ok(())
}

/// Nodes and the issuer of a test on a Postgres of their own, which `ostrel migrate` wrote the layout of.
pub struct PostgresCluster {
    pub stack: Arc<PostgresStack>,
    /// The `backend.postgres` section the nodes were configured with.
    pub section: PostgresSection,
    deployment: Deployment,
}

impl std::ops::Deref for PostgresCluster {
    type Target = Deployment;

    fn deref(&self) -> &Deployment {
        &self.deployment
    }
}

impl std::ops::DerefMut for PostgresCluster {
    fn deref_mut(&mut self) -> &mut Deployment {
        &mut self.deployment
    }
}

impl PostgresCluster {
    /// Starts a server and the pooler `route` names, migrates a schema of the cluster's own, and starts
    /// `options.nodes` nodes that all answer `/readyz` with 200.
    pub async fn start(options: ClusterOptions, route: Route) -> Result<Self, ClusterError> {
        let stack = PostgresStack::start(route).await?;
        let section = stack.section();
        Self::start_on(&stack, section, options, Migration::Run).await
    }

    /// As [`PostgresCluster::start`], on a stack that is already running, configured as `section` says and with
    /// the layout migrated or not as `migration` says. A start that fails leaves the stack, and whatever
    /// `ostrel migrate` wrote in it, as it was.
    pub async fn start_on(
        stack: &Arc<PostgresStack>,
        section: PostgresSection,
        mut options: ClusterOptions,
        migration: Migration,
    ) -> Result<Self, ClusterError> {
        options.extra.backend = BackendChoice::Postgres(section.clone());
        let deployment = Deployment::start(options, stack.node_url(), migration).await?;
        Ok(Self {
            stack: Arc::clone(stack),
            section,
            deployment,
        })
    }
}

#[cfg(test)]
#[path = "postgres_test.rs"]
mod postgres_test;
