//! A node: the sequence it starts in, the ports it serves, the loops it runs and the drain it ends with.

mod audit_log;
pub mod auth;
pub mod control_port;
pub mod drain;
pub mod draws;
pub mod edge_waits;
pub mod embedding;
mod grpc_edge;
pub mod housekeeping;
#[cfg(test)]
#[path = "housekeeping_tasks_test.rs"]
mod housekeeping_tasks_test;
mod http_edge;
mod key_sets;
mod kind_tasks;
mod mcp_mount;
pub mod metered_backend;
mod node_started;
#[cfg(test)]
#[path = "notifications_wiring_test.rs"]
mod notifications_wiring_test;
pub mod ops_port;
mod payload_seal;
pub mod readiness;
mod seats;
#[cfg(test)]
mod seats_test;
pub mod serving;
pub mod shard_metered;
pub mod shard_view;
#[cfg(test)]
#[path = "sharded_dispatch_test.rs"]
mod sharded_dispatch_test;
mod start;
mod startup;
pub mod tls;
mod ui_mount;
pub mod use_cases;
mod wall_clock;
mod writes_end;

use std::future::Future;
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use kind_tasks::{KindLoop, KindsReport, run_kinds};
use ostrel_auth::authz::{CallRuleCache, GroupTargetCache};
use ostrel_auth::cel::CelCompiler;
use ostrel_auth::client::{
    AuthorizationServerMetadata, JwksWarmup, ThrottleObserver, TrustedProxies,
    token_endpoint_url_of_listener,
};
use ostrel_backend::types::{NodeCounts, NodeInfo};
use ostrel_backend::{Backend, BackendError, Clock, LayoutCheckError, check_layout};
use ostrel_config::{
    BackendKind, CanonicalConfig, CanonicalConfigError, Cidr, ClientAuthConfig, ClusterConfig,
    HostPort, ListenerConfig, ListenerKind, SecretSource,
};
use ostrel_control::ClientSource;
use ostrel_control::admin_api::{WriteTasks, login_route};
use ostrel_core::admission::AdmissionPipeline;
use ostrel_core::admission::caller::CallerAuth;
use ostrel_core::armed_waits::TOKEN_BODY_READ_LABEL;
use ostrel_core::attachments::Attachments;
use ostrel_core::auth_failures::AuthFailures;
use ostrel_core::call_authz::CallAuthz;
use ostrel_core::cancellation::Cancellations;
use ostrel_core::cluster_sampler::ClusterSampler;
use ostrel_core::dispatch::group_selection::GroupDraw;
use ostrel_core::dispatch::retry_timers::{RetryTimerQueue, RetryTimers, retry_timers};
use ostrel_core::dispatch::{Dispatcher, WAITER_CAP, Waiters};
use ostrel_core::drain::Drain;
use ostrel_core::jitter::IntervalJitter;
use ostrel_core::local_call_wakes::LocalCallWakes;
use ostrel_core::local_seats::LocalSeats;
use ostrel_core::metrics::{BuildInfo, Metrics};
use ostrel_core::payload_seal::LateSeal;

/// The `listener` label of the connections of the control port, which is no data Listener and has no name.
const CONTROL_LISTENER: &str = "control";
use ostrel_core::node_clock::{BACKEND_TIME_REFRESH_INTERVAL, NodeClock};
use ostrel_core::node_lease::NodeLease;
use ostrel_core::reapers::Reapers;
use ostrel_core::responders::{ResponderSessions, wake_channel};
use ostrel_core::sdk_support::SupportWindow;
use ostrel_core::spans::{AdmitSpans, SpanSink};
use ostrel_core::stop_notices::{StopNotices, follow_stops};
use ostrel_core::sweepers::{SWEPT, Sweepers};
use ostrel_edge_grpc::gateway::authentication::CallerAuthentication;
use ostrel_edge_grpc::gateway::{GatewayService, server};
use ostrel_edge_http::oauth::OAuthRoutes;
use ostrel_registry::ContractRules;
use ostrel_registry::latest_revisions::LatestRevisions;
use ostrel_registry::pipeline::{ContractPipeline, OwnershipRuleError};
use ostrel_values::NodeId;

use self::auth::{ClientAuthUnavailable, ClientAuthentication};
use self::drain::{DrainOf, Housekeeping, Stopper, StreamsEnd, Switch, drain};
use self::draws::Draws;
use self::edge_waits::{body_read_wait, edge_waits};
use self::embedding::Port;
use self::http_edge::{HttpParts, http_routes, token_body_read_timeout};
use self::key_sets::warmed_key_sets;
use self::metered_backend::MeteredBackend;
use self::payload_seal::{PayloadSealUnavailable, payload_seal};
use self::readiness::{Readiness, ReadinessCheck};
use self::serving::{
    BindFailed, CONTROL_AND_OPS_STREAM_LIMIT, Connections, ListenFailed, Transport, serve_port,
};
use self::shard_view::ShardReport;
use self::start::Start;
pub use self::startup::StartStep;
use self::startup::{Checkpoints, Started, Taken, ended};
use self::tls::TlsProblems;
use self::wall_clock::{backend_confirmation, refusal_log, steady_clock, wall_clock, warmup_clock};
use crate::backend::BackendOpenError;
use crate::cli::Cli;
use crate::config_check::{self, ConfigProblems};
use crate::dev::auth::DevAuthUnavailable;
use crate::dev::settings::{DevRefused, DevSettings};
use crate::telemetry::{self, node_spans::NodeSpansError};
use crate::version;
use ostrel_core::admission::pacing::{AdmissionPacing, PacingLimitsInvalid};

/// Why a node did not start. The steps of the startup sequence are taken in order, and the first one that
/// cannot be taken ends the start: a node that half-started would answer calls it cannot serve.
#[derive(Debug, thiserror::Error)]
pub enum StartupAbort {
    #[error("{0}")]
    Config(#[from] ConfigProblems),
    #[error("{0}")]
    Tls(#[from] TlsProblems),
    #[error("{0}")]
    ClientAuth(#[from] ClientAuthUnavailable),
    #[error("{0}")]
    Backend(#[from] BackendOpenError),
    #[error("{0}")]
    Layout(#[from] LayoutCheckError),
    #[error("the backend cannot be read: {0}")]
    BackendUnreadable(#[from] BackendError),
    #[error(
        "the node drained and ends: its housekeeping loop {kind} was given up, and nothing else repairs it"
    )]
    HousekeepingGivenUp { kind: String },
    #[error("registry.ownership: {0}")]
    Ownership(#[from] OwnershipRuleError),
    #[error("{0}")]
    PayloadSeal(#[from] PayloadSealUnavailable),
    #[error("{0}")]
    Bind(#[from] BindFailed),
    #[error("{0}")]
    Listen(#[from] ListenFailed),
    #[error("{0}")]
    Ui(#[from] ui_mount::UiMountError),
    #[error("{0}")]
    Dev(#[from] DevRefused),
    #[error("{0}")]
    DevAuth(#[from] DevAuthUnavailable),
    #[error("{0}")]
    CanonicalConfig(#[from] CanonicalConfigError),
    #[error("{0}")]
    Spans(#[from] NodeSpansError),
    #[error("{0}")]
    AdmissionPacing(#[from] PacingLimitsInvalid),
    #[error("the dev banner cannot be written, so the node does not start: {0}")]
    Banner(std::io::Error),
}

/// Runs the node the config file names until `shutdown` resolves, then drains it.
pub async fn serve(
    cli: &Cli,
    secrets: &SecretSource<'_>,
    shutdown: impl Future<Output = ()>,
) -> Result<(), StartupAbort> {
    serve_decorated(cli, secrets, Box::new(|opened| opened), shutdown).await
}

/// What a program that composes its own node makes of the Backend the node opened, before the node measures
/// and uses it.
pub type DecorateBackend = Box<dyn FnOnce(Box<dyn Backend>) -> Box<dyn Backend> + Send>;

/// Runs the node the config file names like [`serve`], on the Backend `decorate` makes of the one it opened.
pub async fn serve_decorated(
    cli: &Cli,
    secrets: &SecretSource<'_>,
    decorate: DecorateBackend,
    shutdown: impl Future<Output = ()>,
) -> Result<(), StartupAbort> {
    run(Start::Serve { cli }, secrets, decorate, shutdown).await
}

/// Runs a dev node, which says what it is on `banner` before it binds a port, until `shutdown` resolves.
pub async fn dev(
    cli: &Cli,
    control_bind: Option<HostPort>,
    data_bind: Option<HostPort>,
    secrets: &SecretSource<'_>,
    banner: &mut dyn Write,
    shutdown: impl Future<Output = ()>,
) -> Result<(), StartupAbort> {
    let settings = DevSettings::load(&cli.config, &|path| path.exists(), control_bind, data_bind)?;
    run(
        Start::Dev {
            settings: &settings,
            banner,
        },
        secrets,
        Box::new(|opened| opened),
        shutdown,
    )
    .await
}

/// Runs a node until `shutdown` resolves, then drains it.
///
/// The steps are the startup sequence of the deployment-runtime spec, in order: the config, the secrets, the
/// Backend and its layout, the node's lease, the contracts, the housekeeping, then the ports, then ready. Anything a node cannot do it aborts on, because a node that answers on some of its ports is worse
/// than one that is not there.
async fn run(
    mut start: Start<'_>,
    secrets: &SecretSource<'_>,
    decorate: DecorateBackend,
    shutdown: impl Future<Output = ()>,
) -> Result<(), StartupAbort> {
    let mut shutdown = std::pin::pin!(shutdown);
    let mut taken = Taken::nothing();
    let checkpoints = Checkpoints::new(shutdown.as_mut(), start.stop_step());
    let outcome = Box::pin(starting(
        &mut start,
        secrets,
        decorate,
        checkpoints,
        &mut taken,
    ))
    .await;
    ended(taken, outcome).await
}

/// Ends the start with `Started::Stopped` where it was asked to stop, which every step of the start checks
/// by the name of the step it is about to take.
macro_rules! unless_asked_to_stop {
    ($checkpoints:expr, $step:expr) => {
        if $checkpoints.stop_at($step) {
            return Ok(Started::Stopped);
        }
    };
}

/// The startup sequence and, once the node is ready, the node itself until `shutdown` resolves and its
/// drain.
#[expect(
    clippy::too_many_lines,
    reason = "the startup sequence is one ordered list of steps, and splitting it hides the order"
)]
async fn starting(
    start: &mut Start<'_>,
    secrets: &SecretSource<'_>,
    decorate: DecorateBackend,
    mut checkpoints: Checkpoints<'_, impl Future<Output = ()>>,
    taken: &mut Taken,
) -> Result<Started, StartupAbort> {
    unless_asked_to_stop!(checkpoints, StartStep::Config);

    let checked = start.config(secrets)?;
    let users = Arc::new(start.user_auth(checked.user_tokens, start.local_clock()));
    let mut warmed = warmed_key_sets(&checked.federation, checked.control.as_ref(), &users);
    let config = checked.config;
    let served_listeners: Vec<ListenerConfig> = config.listeners.clone();
    let tls_acceptors = tls::acceptors(&served_listeners)?;
    unless_asked_to_stop!(checkpoints, StartStep::ClientAuth);

    let node_id = NodeId::generate();
    let metrics = Arc::new(
        Metrics::new(
            node_id,
            config.observability.metrics.group_label,
            &BuildInfo {
                version: version::BINARY_VERSION,
                protocol: version::gateway_protocol(),
            },
        )
        .with_exemplars(config.observability.metrics.exemplars),
    );
    let throttled: ThrottleObserver = {
        let metrics = Arc::clone(&metrics);
        Arc::new(move |throttled| metrics.token_request_throttled(throttled))
    };
    let client = start.client_auth(&config, secrets, checked.federation, throttled)?;
    warmed.extend(client.iter().flat_map(ClientAuthentication::warmup_targets));
    let loaded_clients = client
        .as_ref()
        .map_or_else(Default::default, ClientAuthentication::client_digests);
    let canonical_config = Arc::new(CanonicalConfig::of_with_clients(&config, &loaded_clients)?);
    let warmup = JwksWarmup::new(warmed);
    unless_asked_to_stop!(checkpoints, StartStep::Backend);

    let opened = start
        .open_backend(
            &config.backend,
            node_started::retention(&config),
            secrets,
            &metrics,
        )
        .await?;
    let opened_shards = opened.shards;
    let unmeasured: &'static dyn Backend = Box::leak(decorate(opened.backend));
    check_layout(unmeasured.layout_version().await?)?;
    unless_asked_to_stop!(checkpoints, StartStep::Lease);

    let clock: &'static NodeClock = Box::leak(Box::new(
        NodeClock::sync(start.local_clock(), unmeasured).await?,
    ));
    let readiness = Arc::new(Readiness::starting(clock.local_shared()));
    readiness.satisfy(ReadinessCheck::ConfigValid);
    readiness.satisfy(ReadinessCheck::SigningKeysLoaded);
    telemetry::announce_node(node_id, &config.observability.logs);
    let draws = start.draws();
    let (timers, retry_queue) = retry_timers();
    let retry_timers = timers.clone();
    let spans = Arc::new(telemetry::node_spans::start(
        &config.observability,
        node_id,
        secrets,
    )?);
    let span_sink: Arc<dyn SpanSink> = spans.sink();
    let span_detail = spans.detail(
        config.observability.logs.include_tenant,
        &config.observability.trace_user_attributes,
    );
    let sampling = spans.sampling();
    let measured = MeteredBackend::new(unmeasured, clock, Arc::clone(&metrics));
    let late_seal = LateSeal::default();
    let measured = match spans.ended(span_detail.clone()) {
        Some(ended) => measured.describing_ends_by(ended.opening_by(late_seal.clone())),
        None => measured,
    };
    let backend: &'static dyn Backend = Box::leak(Box::new(measured));
    let audit = Arc::new(audit_log::audit_log(&config, backend, clock));
    taken.audit(Arc::clone(&audit));
    let seal = Arc::new(
        payload_seal(
            &config,
            secrets,
            backend,
            clock,
            Arc::clone(&audit),
            &metrics,
        )
        .await?,
    );
    late_seal.set(Arc::clone(&seal));
    let write_tasks = WriteTasks::default();
    let published: &'static (dyn Fn() -> NodeCounts + Send + Sync) = Box::leak(Box::new({
        let metrics = Arc::clone(&metrics);
        let readiness = Arc::clone(&readiness);
        move || NodeCounts {
            connections: metrics.open_connections(),
            sessions: u64::try_from(metrics.sessions().current()).unwrap_or_default(),
            draining: readiness.is_draining(),
        }
    }));
    let lease: &'static NodeLease<'static> = Box::leak(Box::new(
        NodeLease::new(
            backend,
            clock.local(),
            NodeInfo {
                node_id,
                version: version::BINARY_VERSION.to_owned(),
                started_at: clock.local_now(),
                counts: None,
                lease_ends_at: None,
            },
        )
        .with_counts(published),
    ));
    taken.lease(lease);
    lease.renew().await?;
    match &opened_shards {
        Some(shards) => {
            shard_view::probe_shards_once(shards.as_ref(), &metrics, &readiness).await?;
        }
        None => housekeeping::probe_once(backend, &readiness).await?,
    }
    let sampled_metrics: &'static Metrics = Box::leak(Box::new(Arc::clone(&metrics)));
    let cluster_sampler: &'static ClusterSampler<'static> = Box::leak(Box::new(
        ClusterSampler::new(backend, clock.local(), node_id, sampled_metrics),
    ));
    cluster_sampler.sample().await;
    // The loops that keep the deadline of what the sample showed start only once the node has bound its ports.
    let _deadline_until_the_loops_start = drain::AbortOnDrop(tokio::spawn(async move {
        match cluster_sampler.keep_the_deadline().await {}
    }));
    audit.record(node_started::node_started(
        version::BINARY_VERSION,
        &canonical_config,
        node_id,
    ));
    unless_asked_to_stop!(checkpoints, StartStep::Contracts);

    let policy = checked.policy.clone();
    let rules: &'static Arc<ContractRules> = Box::leak(Box::new(Arc::new(
        config_check::contract_rules(&config, checked.policy, checked.cel, &checked.tenant),
    )));
    let latest: &'static LatestRevisions =
        Box::leak(Box::new(LatestRevisions::new(Arc::clone(rules))));
    let synced = latest.sync(backend).await?;
    for failed in &synced.failed {
        tracing::error!(%failed, "a contract revision this node holds no longer loads");
    }
    telemetry::warn_about_unencrypted_token_forwarding(&latest.unencrypted_token_forwarders());
    telemetry::warn_about_inert_sections(&ostrel_config::inert_sections_set(&config));
    unless_asked_to_stop!(checkpoints, StartStep::Housekeeping);

    let cel: &'static CelCompiler = rules.cel();
    let authz_defaults = Box::leak(Box::new(checked.authz_defaults));
    let caller_auth = client.as_ref().map(|client| {
        CallerAuth::new(
            Arc::clone(&client.auth),
            checked.tenant,
            authz_defaults.clone(),
            refusal_log(start.local_clock()),
        )
        .with_user_auth(Arc::clone(&users))
    });

    let warming = warmup.start(warmup_clock(clock));

    let streams = Drain::new();
    let switch = Switch::new();
    let stops = StopNotices::new();
    let kinds_report = Arc::new(KindsReport::new(Arc::clone(&metrics)));
    let loops = housekeeping_loops(Loops {
        kinds_report: Arc::clone(&kinds_report),
        backend,
        clock,
        latest,
        lease,
        config: &config,
        readiness: Arc::clone(&readiness),
        node_id,
        kind: opened.kind,
        shards: opened_shards.clone(),
        stop: switch.stopper(),
        metrics: Arc::clone(&metrics),
        cluster_sampler,
        retry_queue,
        retry_timers: timers,
        draws,
        stops: stops.clone(),
    });
    tokio::pin!(loops);
    let mut housekeeping = Housekeeping::new(switch, loops);

    readiness.satisfy(ReadinessCheck::TasksRunning);
    let mut ports = Switch::watched_by(Arc::clone(&readiness));
    let mut ops = Switch::new();
    let served = Connections::new();
    let ops_connections = Connections::new();

    unless_asked_to_stop!(checkpoints, StartStep::Ops);
    start.announce()?;
    let ops_listener = start.bind(Port::Ops, &config.ops.bind).await?.listen()?;
    serve_port(
        &mut ops,
        "the ops port",
        ops_listener,
        &ops_connections,
        clock.local(),
        ops_port::router(
            Arc::clone(&readiness),
            ops_port::Scrape {
                metrics: Arc::clone(&metrics),
                invalid_ops: Arc::new(|| latest.invalid_op_count()),
            },
        ),
        CONTROL_AND_OPS_STREAM_LIMIT,
    );

    let control_port = if let (Some(authenticated), Some(control_auth)) =
        (client.as_ref(), start.control(checked.control))
    {
        let pipeline: &'static ContractPipeline = Box::leak(Box::new(ContractPipeline::new(
            Arc::clone(rules),
            &config.registry.ownership,
            clock.local_shared(),
        )?));
        unless_asked_to_stop!(checkpoints, StartStep::Control);
        let control_listener = start.bind(Port::Control, &config.control.bind).await?;
        let source = ClientSource::new(
            TrustedProxies::new(config.control.trusted_proxies.clone()),
            Arc::clone(&authenticated.limits),
            steady_clock(clock),
        );
        let control_auth = Arc::new(control_auth);
        let admin_api = control_port::admin_api(
            control_port::ContractParts {
                pipeline,
                backend,
                latest,
            },
            Arc::clone(&control_auth),
            wall_clock(clock),
            control_port::Recording {
                audit: Arc::clone(&audit),
                tasks: write_tasks.clone(),
                failures: metrics.auth_failures(),
                source: source.clone(),
            },
            control_port::Shown {
                canonical_config: Arc::clone(&canonical_config),
                listeners: config.listeners.clone().into(),
                client_auth: client.as_ref().map(|client| Arc::clone(&client.auth)),
                seal: Arc::clone(&seal),
                node_id,
                shards: opened_shards.clone(),
            },
        );
        let mcp = mcp_mount::mcp_routes(mcp_mount::Mount {
            config: &config,
            control_auth: Arc::clone(&control_auth),
            admin: admin_api.clone(),
            bound: control_listener.local_addr(),
            now: wall_clock(clock),
            audit: Arc::clone(&audit),
            failures: metrics.auth_failures(),
            source: source.clone(),
            signs_in: start.signs_in_people(),
        });
        let ui = ui_mount::ui_routes(ui_mount::Mount {
            config: &config,
            secrets,
            control_auth,
            admin: admin_api.clone(),
            bound: control_listener.local_addr(),
            now: wall_clock(clock),
            audit: Arc::clone(&audit),
            source,
            signs_in: start.signs_in_people(),
        })?;
        let admin_api = match ui {
            Some(ui) => admin_api.merge(ui),
            None => admin_api,
        };
        let serving_mcp = mcp.is_some();
        let admin_api = match mcp {
            Some(mcp) => admin_api.merge(mcp),
            None => admin_api,
        };
        let admin_api = admin_api.merge(login_route(control_port::login_discovery(&config.auth)));
        let admin_api = match (&client, config.auth.client.as_ref()) {
            (Some(client), Some(client_config)) => admin_api.merge(oauth_routes(
                client,
                clock,
                client_config,
                config.control.trusted_proxies.clone(),
                &token_endpoint_url_of_listener(
                    false,
                    config.control.bind.host(),
                    config.control.bind.port(),
                ),
                token_body_read_timeout(None),
                metrics.auth_failures(),
            )),
            _ => admin_api,
        };
        let admin_api = match mcp_mount::resource_base(&config).filter(|_named| serving_mcp) {
            Some(base) => ostrel_control::mcp::challenging_with_resource_metadata(admin_api, &base),
            None => admin_api,
        };
        Some((control_listener, admin_api))
    } else {
        tracing::warn!(
            "the control port is not served: `auth.control` configures no control auth to protect it"
        );
        None
    };
    let mut data_ports = Vec::new();

    if let (Some(client), Some(caller_auth)) = (client.as_ref(), caller_auth) {
        let waiters: &'static Waiters = Box::leak(Box::new(Waiters::new(WAITER_CAP)));
        let seats = seats::counted_in(&metrics);
        let claim_lease = config.responders.lease_ttl.as_duration();
        let pacing = AdmissionPacing::new(
            config.node.admission_queue_bound,
            config.node.admission_max_in_flight,
        )?
        .measured_by(Arc::clone(&metrics));
        let seating: &'static LocalSeats = Box::leak(Box::new(Arc::clone(&seats)));
        let admission: &'static AdmissionPipeline<'static> = Box::leak(Box::new(
            AdmissionPipeline::new(
                backend,
                latest,
                clock,
                &caller_auth,
                cel,
                &config.metadata,
                &config.housekeeping,
                &config.quotas,
                node_id,
            )
            .measured_by(Arc::clone(&metrics))
            .saying_refusals_by(refusal_log(start.local_clock()))
            .refusing_while_unconfirmed_by(backend_confirmation(start.local_clock()))
            .paced_by(pacing)
            .describing_admissions_by(AdmitSpans::new(
                Arc::clone(&span_sink),
                span_detail.clone(),
                sampling,
            ))
            .backing_off_by(draws.backoff)
            .drawing_span_ids_by(draws.span_ids)
            .arming_retries_on(retry_timers.clone())
            .holding_waiters(waiters)
            .dispatching_locally(Arc::clone(&seats), claim_lease)
            .sealing_by(Arc::clone(&seal))
            .caching_programs_in(Arc::new(CallRuleCache::default()))
            .caching_targets_in(Arc::new(GroupTargetCache::default())),
        ));
        let waiting = Dispatcher::new(
            backend,
            clock,
            node_id,
            &config.housekeeping,
            GroupDraw::UNIFORM,
        )
        .backing_off_by(draws.backoff)
        .drawing_span_ids_by(draws.span_ids)
        .arming_retries_on(retry_timers.clone())
        .dispatching_locally(seating, claim_lease)
        .counting_in(sampled_metrics)
        .holding(waiters);
        let waiters_stop = ports.signal();
        ports.run(
            "the waiters of waiting calls",
            serve_waiters(waiting, backend, waiters_stop),
        );
        let local_wakes = LocalCallWakes::new();
        let attachments: &'static Attachments<'static> = Box::leak(Box::new(
            Attachments::new(
                backend,
                clock,
                CallAuthz::new(latest, cel, authz_defaults),
                &config.housekeeping,
            )
            .describing_attaches_by(
                AdmitSpans::new(Arc::clone(&span_sink), span_detail.clone(), sampling),
                draws.span_ids,
            )
            .opening_by(Arc::clone(&seal))
            .waking_locally(Arc::clone(&local_wakes)),
        ));
        let cancellations: &'static Cancellations<'static> = Box::leak(Box::new(
            Cancellations::new(
                backend,
                clock.local(),
                CallAuthz::new(latest, cel, authz_defaults),
            )
            .audited_by(Arc::clone(&audit)),
        ));
        let (wake_requests, wake_queue) = wake_channel();
        let sessions: &'static ResponderSessions<'static> = Box::leak(Box::new(
            ResponderSessions::new(
                backend,
                latest,
                Arc::new(policy),
                clock,
                cel,
                authz_defaults,
                &config.responders,
                &config.caps,
                node_id,
            )
            .backing_off_by(draws.backoff)
            .drawing_span_ids_by(draws.span_ids)
            .arming_retries_on(retry_timers.clone())
            .sealing_by(Arc::clone(&seal))
            .waking_locally(local_wakes)
            .waking_waiting_calls(&config.housekeeping, wake_requests),
        ));
        let waking = ports.signal();
        ports.run("the wake loop", async move {
            tokio::select! {
                () = sessions.serve_wakes(wake_queue) => {}
                () = sessions.serve_queue_wakes() => {}
                () = waking => {}
            }
        });
        let calls = use_cases::call_use_cases(use_cases::CallParts {
            admission,
            attachments,
            cancellations,
            backend,
            metrics: Arc::clone(&metrics),
            seal: Arc::clone(&seal),
            clock,
        });
        let responders = use_cases::responder_use_cases(
            sessions,
            &client.auth,
            wall_clock(clock),
            metrics.sessions(),
            metrics.auth_failures(),
        );
        let sdks = SupportWindow::new(start.release(), &config.sdk);
        for (listener, tls) in served_listeners.iter().zip(tls_acceptors) {
            unless_asked_to_stop!(checkpoints, StartStep::Listener);
            let bound_listener = start
                .bind(Port::Listener(&listener.name), &listener.bind)
                .await?;
            let routes = match listener.kind {
                ListenerKind::Grpc => grpc_routes(GatewayService {
                    calls: calls.clone(),
                    responders: responders.clone(),
                    authentication: CallerAuthentication::new(
                        listener.clone(),
                        caller_auth.clone(),
                        wall_clock(clock),
                    )
                    .counting(metrics.auth_failures())
                    .reading_users_for_stream_caps_by(Arc::new(users.saying_nothing())),
                    drain: streams.signal(),
                    sdks: sdks.clone(),
                    node_id,
                    keepalive_interval: config.housekeeping.invoke_keepalive_interval.as_duration(),
                    claim_interval: config.housekeeping.poll_interval.as_duration(),
                    stops: stops.clone(),
                    waits: edge_waits(clock),
                    logged_user_attributes: config.observability.log_user_attributes.clone(),
                    user_streams: grpc_edge::user_streams(listener),
                    seats: Arc::clone(&seats),
                }),
                ListenerKind::Http => http_routes(
                    listener,
                    HttpParts {
                        calls: calls.clone(),
                        drain: streams.signal(),
                        caller_auth: caller_auth.clone(),
                        backend,
                        latest,
                        clock,
                        node_id,
                        config: &config,
                        failures: metrics.auth_failures(),
                    },
                ),
            };
            let routes = match config
                .auth
                .client
                .as_ref()
                .filter(|_| listener.serves_oauth())
            {
                Some(client_config) => routes.merge(oauth_routes(
                    client,
                    clock,
                    client_config,
                    listener.trusted_proxies.clone(),
                    &token_endpoint_url_of_listener(
                        listener.tls.is_some(),
                        listener.bind.host(),
                        listener.bind.port(),
                    ),
                    token_body_read_timeout(listener.http.as_ref()),
                    metrics.auth_failures(),
                )),
                None => routes,
            };
            data_ports.push((
                bound_listener,
                routes,
                Transport::of_listener(listener, tls)
                    .counted(metrics.connections_on(&listener.name)),
            ));
        }
    }

    unless_asked_to_stop!(checkpoints, StartStep::Listening);
    let control_port = control_port
        .map(|(bound_control, admin_api)| {
            bound_control.listen().map(|listener| (listener, admin_api))
        })
        .transpose()?;
    let data_ports = data_ports
        .into_iter()
        .map(|(bound_listener, router, transport)| {
            bound_listener
                .listen()
                .map(|listener| (listener, router, transport))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if let Some((control_listener, admin_api)) = control_port {
        serve_port(
            &mut ports,
            "the control port",
            control_listener,
            &served,
            clock.local(),
            admin_api,
            Transport::from(CONTROL_AND_OPS_STREAM_LIMIT)
                .counted(metrics.connections_on(CONTROL_LISTENER)),
        );
    }
    for (listener, router, transport) in data_ports {
        serve_port(
            &mut ports,
            "a data listener",
            listener,
            &served,
            clock.local(),
            router,
            transport,
        );
    }

    taken.handed_to_drain();
    readiness.satisfy(ReadinessCheck::NotDraining);
    let mut shutdown = checkpoints.into_shutdown();
    let mut ending = std::pin::pin!(kinds_report.until_ending(shutdown.as_mut()));
    let ended_before_ready = housekeeping
        .alongside(async {
            tokio::select! {
                () = readiness.until_satisfied(ReadinessCheck::ContractsLoaded) => None,
                ended = ending.as_mut() => Some(ended),
            }
        })
        .await;
    let ended = if let Some(ended) = ended_before_ready {
        ended
    } else {
        start.ready();
        tracing::info!(%node_id, "this node is ready");
        housekeeping.alongside(ending).await
    };
    warming.stop().await;
    let drain_timeout = config.node.drain_timeout.as_duration();
    let shutdown_grace = config.node.shutdown_grace.as_duration();
    let ready_grace = config.node.ready_grace.as_duration();
    let ends_by = tokio::time::Instant::now() + ready_grace + drain_timeout + shutdown_grace;
    let taken_steps = drain(DrainOf {
        readiness: &readiness,
        streams: &streams,
        listeners: ports,
        connections: &served,
        housekeeping: &mut housekeeping,
        lease,
        streams_end: StreamsEnd {
            backend,
            clock: clock.local(),
            node_id,
            grace: config.node.stream_drain_grace.as_duration(),
        },
        spans: &spans,
        writes_idle: write_tasks.idle(),
        ready_grace,
        timeout: drain_timeout,
        ends_by,
    })
    .await;
    tracing::info!(steps = ?taken_steps, "this node drained");
    ops.stopped_within(shutdown_grace, ends_by, &ops_connections)
        .await;
    writes_end::finish_audit(&audit, ends_by).await;
    ended.result()
}

/// The parts of a node its loops read.
struct Loops<'a> {
    kinds_report: Arc<KindsReport>,
    backend: &'static dyn Backend,
    clock: &'static NodeClock,
    latest: &'static LatestRevisions,
    lease: &'static NodeLease<'static>,
    config: &'a ClusterConfig,
    readiness: Arc<Readiness>,
    node_id: NodeId,
    kind: BackendKind,
    /// The shards of a sharded Backend, which the readiness probe asks one by one.
    shards: Option<Arc<dyn ShardReport>>,
    stop: Stopper,
    metrics: Arc<Metrics>,
    /// The sampler the node's first sample was taken by, so that the deadline of what it showed is kept.
    cluster_sampler: &'a ClusterSampler<'a>,
    retry_queue: RetryTimerQueue,
    retry_timers: RetryTimers,
    draws: Draws,
    /// Where the stops the Backend announces to this node are handed to the Sessions it serves.
    stops: StopNotices,
}

/// Probes the Backend until `stop`: as one Backend, or shard by shard when it is sharded.
async fn probe_the_backend(
    backend: &'static dyn Backend,
    shards: Option<Arc<dyn ShardReport>>,
    metrics: &Metrics,
    readiness: &Readiness,
    stop: impl Future<Output = ()>,
) {
    match shards {
        Some(shards) => {
            housekeeping::probe_shards(shards.as_ref(), metrics, readiness, stop).await;
        }
        None => housekeeping::probe_backend(backend, readiness, stop).await,
    }
}

/// Serves the waiting calls until `stop`, following the Backend's notifications only if it publishes any.
async fn serve_waiters(
    waiting: Dispatcher<'static>,
    backend: &'static dyn Backend,
    stop: impl Future<Output = ()>,
) {
    let notified = backend.capabilities().notifications;
    tokio::select! {
        () = waiting.serve(notified) => {}
        () = stop => {}
    }
}

/// Hands the stops the Backend announces to this node to its Sessions, for a Backend that announces anything.
async fn follow_stop_notices(
    backend: &'static dyn Backend,
    clock: &'static NodeClock,
    node_id: NodeId,
    stops: &StopNotices,
    config: &ClusterConfig,
    stop: Stopper,
) {
    if backend.capabilities().notifications {
        let retry_after = config.housekeeping.poll_interval.as_duration();
        stopped(
            follow_stops(backend, clock.local(), node_id, stops, retry_after),
            stop.signal(),
        )
        .await;
    }
}

/// Every loop a node runs while it serves, driven together until the housekeeping switch is flipped. The
/// node's run polls them until it shuts down and its drain polls them until the connections are gone.
///
/// Each reaper kind and each sweeper family runs on a task of its own, so a pass of one that stalls delays no
/// other; the rest interleave on the task that polls this future, which also owns the tasks: dropping it
/// aborts them.
async fn housekeeping_loops(loops: Loops<'_>) {
    let Loops {
        kinds_report,
        backend,
        clock,
        latest,
        lease,
        config,
        readiness,
        node_id,
        kind,
        shards,
        stop,
        metrics,
        cluster_sampler,
        retry_queue,
        retry_timers,
        draws,
        stops,
    } = loops;
    let dispatcher = || {
        Dispatcher::new(
            backend,
            clock,
            node_id,
            &config.housekeeping,
            GroupDraw::UNIFORM,
        )
        .backing_off_by(draws.backoff)
        .drawing_span_ids_by(draws.span_ids)
        .arming_retries_on(retry_timers.clone())
    };
    let reapers = Arc::new(
        Reapers::new(
            backend,
            dispatcher(),
            &config.housekeeping,
            IntervalJitter::UNIFORM,
        )
        .measured_by(Arc::clone(&metrics)),
    );
    let timing_retries = dispatcher();
    let sweepers = Arc::new(Sweepers::new(
        backend,
        clock.local(),
        &config.housekeeping,
        IntervalJitter::UNIFORM,
    ));
    let kinds = reaper_and_sweeper_loops(&reapers, &sweepers, &stop);
    tokio::join!(
        run_kinds(
            kinds,
            stop.clone(),
            Arc::clone(&readiness),
            clock.local(),
            &kinds_report
        ),
        cluster_sampler.run_until(stop.clone().signal()),
        lease.hold(stop.clone().signal()),
        stopped(
            housekeeping::follow_contracts(
                latest,
                backend,
                clock.local(),
                config.housekeeping.contracts_poll_interval.as_duration(),
                &readiness,
            ),
            stop.clone().signal()
        ),
        stopped(
            clock.follow(backend, BACKEND_TIME_REFRESH_INTERVAL),
            stop.clone().signal()
        ),
        stopped(
            timing_retries.serve_retry_timers(retry_queue),
            stop.clone().signal()
        ),
        follow_stop_notices(backend, clock, node_id, &stops, config, stop.clone()),
        probe_the_backend(backend, shards, &metrics, &readiness, stop.clone().signal()),
        single_replica_warning(kind, clock.local(), node_id, stop.clone().signal()),
    );
}

/// The loops of every reaper kind and every sweeper family, each on a task of its own.
fn reaper_and_sweeper_loops(
    reapers: &Arc<Reapers<'static>>,
    sweepers: &Arc<Sweepers<'static>>,
    stop: &Stopper,
) -> Vec<KindLoop> {
    let reaping = Reapers::KINDS.into_iter().map(|expiry| {
        let reapers = Arc::clone(reapers);
        let stop = stop.clone();
        KindLoop::new(
            format!("reaper:{}", ostrel_core::metrics::expiry_kind_label(expiry)),
            move || {
                let reapers = Arc::clone(&reapers);
                let stop = stop.clone().signal();
                async move { reapers.run_until(expiry, stop).await }
            },
        )
    });
    let sweeping = SWEPT.into_iter().map(|family| {
        let sweepers = Arc::clone(sweepers);
        let stop = stop.clone();
        KindLoop::new(
            format!("sweeper:{}", ostrel_core::metrics::sweep_kind_label(family)),
            move || {
                let sweepers = Arc::clone(&sweepers);
                let stop = stop.clone().signal();
                async move { sweepers.run_kind_until(family, stop).await }
            },
        )
    });
    reaping.chain(sweeping).collect()
}

/// Runs `loop_without_end` until `stop`, for the loops the domain gives no stop of their own.
async fn stopped(loop_without_end: impl Future<Output = ()>, stop: impl Future<Output = ()>) {
    tokio::select! {
        () = loop_without_end => {}
        () = stop => {}
    }
}

/// Warns about the in-memory Backend for as long as a node runs on one, and about nothing otherwise.
async fn single_replica_warning(
    kind: BackendKind,
    clock: &dyn Clock,
    node_id: NodeId,
    stop: impl Future<Output = ()>,
) {
    match kind {
        BackendKind::Memory => {
            housekeeping::warn_about_a_single_replica(clock, node_id, stop).await;
        }
        BackendKind::Redis | BackendKind::Postgres => stop.await,
    }
}

/// The routes of one gRPC Listener: the Gateway service, a `tower` service rather than a route, so it answers
/// every path the OAuth routes do not.
fn grpc_routes(service: GatewayService) -> Router {
    Router::new().fallback_service(server(service))
}

/// The OAuth routes of a port, on the token endpoint limits every port of the node shares: a second set per
/// port would double what one source may spend against the token endpoint. Token time and the time the
/// limits are decided at both come from the node's clock. `trusted_proxies` are the proxies whose
/// `X-Forwarded-For` names the client: a listener's `trusted_proxies`, the control port's `control.trusted_proxies`. `token_endpoint_url` is where the port
/// serves the token endpoint, which an assertion may name as its audience; a token request body has
/// `body_read_timeout` to arrive, the one of the port's `http.body_read_timeout`.
fn oauth_routes(
    client: &ClientAuthentication,
    clock: &'static NodeClock,
    client_config: &ClientAuthConfig,
    trusted_proxies: Vec<Cidr>,
    token_endpoint_url: &str,
    body_read_timeout: Duration,
    failures: AuthFailures,
) -> Router {
    OAuthRoutes::new(
        Arc::clone(&client.auth),
        Arc::clone(&client.limits),
        &AuthorizationServerMetadata::from_config(client_config),
        TrustedProxies::new(trusted_proxies),
        wall_clock(clock),
    )
    .limited_at(steady_clock(clock))
    .arriving_at(token_endpoint_url)
    .reading_bodies_within(
        body_read_timeout,
        body_read_wait(clock, &TOKEN_BODY_READ_LABEL),
    )
    .counting(failures)
    .into_router()
}
