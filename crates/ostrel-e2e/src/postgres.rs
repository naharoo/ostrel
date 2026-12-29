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

/// The server and whatever stands between it and the nodes.
pub struct PostgresStack {
    route: Route,
    server: Container,
    bouncer: Option<Container>,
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
        }))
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
        let failed = |detail: String| PostgresUnavailable::Command {
            command: command.join(" "),
            detail,
        };
        let mut ran = self
            .server
            .container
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

    /// Where the nodes send their commands.
    pub fn node_url(&self) -> &str {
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
