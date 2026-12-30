//! The metrics of a node, and the one place their names, types and labels are spelled.
//!
//! Every metric carries the `node` label as a constant of the registry, so no recording method takes one.
//! A label is a bounded name from a contract, a config or a fixed enum, never something that identifies a
//! call, a caller or a user.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::hash::Hash;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use ostrel_auth::client::Throttled;
use ostrel_backend::BackendError;
use ostrel_backend::types::{ClusterCounts, ExpiryKind, StreamDirection, SweepKind};
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, OutcomeCode};
use ostrel_values::NodeId;
use prometheus_client::encoding::{
    EncodeLabel as _, EncodeLabelSet, EncodeMetric, LabelSetEncoder, prometheus_text, text,
};
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::exemplar::HistogramWithExemplars;
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::gauge::Gauge;
use prometheus_client::metrics::histogram::{Histogram, exponential_buckets};
use prometheus_client::registry::Registry;

use crate::auth_failures::AuthFailures;
use crate::cluster_gauges::ClusterSeries;
use crate::local_seats::{LocalSeats, SeatRefusals};
use crate::observation::{AttemptEnded, CallFinished, Redelivered, Retried};
use crate::open_count::OpenCount;

pub const CONTENT_TYPE: &str = prometheus_text::CONTENT_TYPE;

/// The `OpenMetrics` exposition, which carries exemplars and ends with `# EOF`.
pub const OPENMETRICS_CONTENT_TYPE: &str =
    "application/openmetrics-text; version=1.0.0; charset=utf-8";

/// What `ostrel_build_info` reports about this node.
#[derive(Debug, Clone, Copy)]
pub struct BuildInfo<'a> {
    pub version: &'a str,
    pub protocol: &'a str,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct OpLabels {
    op: String,
}

/// Why a node refused an admission before it asked the Backend anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdmissionRefusal {
    /// The Backend stopped confirming admissions and the node refuses them ahead of it.
    BackendUnconfirmed,
    /// The admission queue held its bound.
    QueueFull,
    /// The deadline of the call had passed when its turn came, or while it waited.
    DeadlinePassed,
}

impl AdmissionRefusal {
    const ALL: [Self; 3] = [
        Self::BackendUnconfirmed,
        Self::QueueFull,
        Self::DeadlinePassed,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::BackendUnconfirmed => "backend_unconfirmed",
            Self::QueueFull => "queue_full",
            Self::DeadlinePassed => "deadline_passed",
        }
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct AdmissionRefusalLabels {
    reason: &'static str,
}

/// One counter per reason, each shown from the start at zero and always in the same order, which a family of
/// labelled counters does not keep.
#[derive(Debug, Default)]
struct RefusalCounters {
    backend_unconfirmed: Counter,
    queue_full: Counter,
    deadline_passed: Counter,
}

impl RefusalCounters {
    fn of(&self, reason: AdmissionRefusal) -> &Counter {
        match reason {
            AdmissionRefusal::BackendUnconfirmed => &self.backend_unconfirmed,
            AdmissionRefusal::QueueFull => &self.queue_full,
            AdmissionRefusal::DeadlinePassed => &self.deadline_passed,
        }
    }
}

impl prometheus_client::collector::Collector for RefusalCounters {
    fn encode(
        &self,
        mut encoder: prometheus_client::encoding::DescriptorEncoder<'_>,
    ) -> Result<(), fmt::Error> {
        let mut family = encoder.encode_descriptor(
            "ostrel_admission_refusals",
            "Admissions this node refused before any Backend command, by reason",
            None,
            prometheus_client::metrics::MetricType::Counter,
        )?;
        for reason in AdmissionRefusal::ALL {
            self.of(reason)
                .encode(family.encode_family(&AdmissionRefusalLabels {
                    reason: reason.label(),
                })?)?;
        }
        Ok(())
    }
}

/// The reasons the seats of the node refused a reservation, read from the seats when the endpoint is scraped, each
/// shown from the start at zero and always in the same order.
#[derive(Debug, Default)]
struct SeatRefusalSeries {
    seats: OnceLock<Arc<LocalSeats>>,
}

impl prometheus_client::collector::Collector for SeatRefusalSeries {
    fn encode(
        &self,
        mut encoder: prometheus_client::encoding::DescriptorEncoder<'_>,
    ) -> Result<(), fmt::Error> {
        let refused = self
            .seats
            .get()
            .map_or_else(SeatRefusals::default, |seats| seats.refusals());
        let mut family = encoder.encode_descriptor(
            "ostrel_dispatch_local_refusals",
            "Reservations of a seat of this node for a dispatch that found none, by reason",
            None,
            prometheus_client::metrics::MetricType::Counter,
        )?;
        for (reason, count) in [
            ("no_seat", refused.no_seat),
            ("no_room", refused.no_room),
            ("no_credit", refused.no_credit),
        ] {
            let counter = Counter::<u64>::default();
            counter.inc_by(count);
            counter.encode(family.encode_family(&AdmissionRefusalLabels { reason })?)?;
        }
        Ok(())
    }
}

/// The series of the admission pacing: the queue's depth and wait, and the refusals by reason, each reason shown
/// from the start at zero.
#[derive(Debug)]
struct PacingSeries {
    queue_depth: Gauge,
    queue_wait: Histogram,
    refusals: Arc<RefusalCounters>,
}

/// From 0.5 ms to 16 s, as one admission takes.
fn queue_wait_histogram() -> Histogram {
    Histogram::new(exponential_buckets(0.0005, 2.0, 16))
}

impl PacingSeries {
    fn registered(registry: &mut Registry) -> Self {
        let queue_depth = Gauge::default();
        registry.register(
            "ostrel_admission_queue_depth",
            "Admissions waiting in this node's queue for a place under the admission cap",
            queue_depth.clone(),
        );
        let queue_wait = queue_wait_histogram();
        registry.register(
            "ostrel_admission_queue_wait_seconds",
            "Seconds an admission waited in this node's queue before it was sent to the Backend or refused",
            queue_wait.clone(),
        );
        let refusals = Arc::new(RefusalCounters::default());
        registry.register_collector(Box::new(Arc::clone(&refusals)));
        Self {
            queue_depth,
            queue_wait,
            refusals,
        }
    }
}

/// What a limit of the token endpoint refused: the limit, and the Client it concerns (empty for an address, which
/// is never a label).
#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct TokenThrottleLabels {
    limit: &'static str,
    client: String,
}

impl TokenThrottleLabels {
    const SOURCE: &'static str = "source";
    const CLIENT: &'static str = "client";

    fn of(throttled: Throttled<'_>) -> Self {
        match throttled {
            Throttled::Source => Self::source(),
            Throttled::Client(client) => Self {
                limit: Self::CLIENT,
                client: client.to_owned(),
            },
        }
    }

    fn source() -> Self {
        Self {
            limit: Self::SOURCE,
            client: String::new(),
        }
    }
}

/// What the Backend answered to a call that claims a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DedupResult {
    /// The Backend created the Dedup Record.
    New,
    /// A duplicate of a call that has not finished.
    Attached,
    /// A duplicate of a call whose kept result is returned.
    Cached,
    /// A duplicate of a call whose kept result is gone.
    Expired,
    /// The key is held for another request.
    Conflict,
}

impl DedupResult {
    const fn label(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Attached => "attached",
            Self::Cached => "cached",
            Self::Expired => "expired",
            Self::Conflict => "conflict",
        }
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct ListenerLabels {
    listener: String,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct StreamItemLabels {
    op: String,
    direction: &'static str,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct DedupLabels {
    op: String,
    result: &'static str,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct ThrottleLabels {
    op: String,
    quota: String,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct CallLabels {
    op: String,
    exchange_pattern: &'static str,
    outcome: &'static str,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct CallOutcomeLabels {
    op: String,
    outcome: &'static str,
}

/// The labels of an attempt. The `group` label is left out of the series where the config turns it off,
/// which a derived label set cannot express: an absent value would still be a label with an empty value.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct AttemptLabels {
    op: String,
    group: Option<String>,
    outcome: &'static str,
}

impl EncodeLabelSet for AttemptLabels {
    fn encode(&self, encoder: &mut LabelSetEncoder<'_>) -> Result<(), fmt::Error> {
        ("op", self.op.as_str()).encode(encoder.encode_label())?;
        if let Some(group) = &self.group {
            ("group", group.as_str()).encode(encoder.encode_label())?;
        }
        ("outcome", self.outcome).encode(encoder.encode_label())
    }
}

/// The labels of a redelivery, whose `group` is left out where the config turns it off, as an attempt's is.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct RedeliveryLabels {
    op: String,
    group: Option<String>,
}

impl EncodeLabelSet for RedeliveryLabels {
    fn encode(&self, encoder: &mut LabelSetEncoder<'_>) -> Result<(), fmt::Error> {
        ("op", self.op.as_str()).encode(encoder.encode_label())?;
        if let Some(group) = &self.group {
            ("group", group.as_str()).encode(encoder.encode_label())?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct RetryLabels {
    op: String,
    outcome: &'static str,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct KindLabels {
    kind: &'static str,
}

/// The name of a housekeeping loop of the node, from the fixed set of its reaper and sweeper kinds.
#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct HousekeepingKindLabels {
    kind: String,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct KmsLabels {
    operation: &'static str,
    outcome: &'static str,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct MethodLabels {
    shard: String,
    method: &'static str,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct MethodFailureLabels {
    shard: String,
    method: &'static str,
    kind: &'static str,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct ShardLabels {
    shard: String,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct BuildLabels {
    version: String,
    protocol: String,
}

/// The only labels an exemplar carries: the trace the observation belongs to.
#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct TraceLabels {
    trace_id: String,
}

type DurationHistogram = HistogramWithExemplars<TraceLabels>;
type HistogramFamily<Labels> = Family<Labels, DurationHistogram, fn() -> DurationHistogram>;

/// From 5 ms to about 78 minutes: a call lasts as long as its op's timeout allows.
fn call_duration_histogram() -> DurationHistogram {
    HistogramWithExemplars::new(exponential_buckets(0.005, 2.5, 16))
}

/// From 0.5 ms to 16 s: what one admission or one Backend request takes.
fn request_duration_histogram() -> DurationHistogram {
    HistogramWithExemplars::new(exponential_buckets(0.0005, 2.0, 16))
}

fn build_info_gauge(build: &BuildInfo<'_>) -> Family<BuildLabels, Gauge> {
    let family = Family::<BuildLabels, Gauge>::default();
    family
        .get_or_create(&BuildLabels {
            version: build.version.to_owned(),
            protocol: build.protocol.to_owned(),
        })
        .set(1);
    family
}

/// A family of counters, registered under `name` (which the exposition ends in `_total`).
fn counters<Labels>(registry: &mut Registry, name: &str, help: &str) -> Family<Labels, Counter>
where
    Labels: Clone + Hash + Eq + EncodeLabelSet + fmt::Debug + Send + Sync + 'static,
{
    let family = Family::default();
    registry.register(name, help, family.clone());
    family
}

/// The counter of the requests a node sends to the key service.
fn kms_counter(registry: &mut Registry) -> Family<KmsLabels, Counter> {
    counters(
        registry,
        "ostrel_kms_requests",
        "Requests this node sent to the key service, each attempt once",
    )
}

/// The counters of what an admission answered: a dedup result and a refusing quota.
fn admission_counters(
    registry: &mut Registry,
) -> (
    Family<DedupLabels, Counter>,
    Family<ThrottleLabels, Counter>,
) {
    let dedup = counters(
        registry,
        "ostrel_dedup",
        "Calls that claimed an idempotency key, by what the Backend answered",
    );
    let throttled = counters(
        registry,
        "ostrel_throttled",
        "Admission tries a quota refused",
    );
    (dedup, throttled)
}

/// The gauges that describe this node's registry and build: the invalid ops, which the node updates, and the
/// build info.
fn registry_gauges(registry: &mut Registry, build: &BuildInfo<'_>) -> Gauge {
    let invalid_ops = Gauge::default();
    registry.register(
        "ostrel_registry_invalid_ops",
        "Ops of the latest revisions that are invalid",
        invalid_ops.clone(),
    );
    registry.register(
        "ostrel_build_info",
        "The version and protocol of this node, always 1",
        build_info_gauge(build),
    );
    invalid_ops
}

/// The gauges of what is open on this node: connections by listener, and Responder Sessions.
fn auth_failures_counter(registry: &mut Registry) -> AuthFailures {
    let auth_failures = AuthFailures::default();
    registry.register(
        "ostrel_auth_failures",
        "Credentials a surface of this node refused, by the surface and a fixed reason",
        auth_failures.counted.clone(),
    );
    auth_failures
}

/// The counter of the token requests the limits of the token endpoint refused. The series of the address limit
/// is there from the start, so that the metric shows before the first refusal; a Client's series is made by its
/// first.
fn token_throttle_counter(registry: &mut Registry) -> Family<TokenThrottleLabels, Counter> {
    let throttled = counters(
        registry,
        "ostrel_token_requests_throttled",
        "Token requests a limit of the token endpoint refused, by the limit and the Client it concerns",
    );
    {
        let _source = throttled.get_or_create(&TokenThrottleLabels::source());
    }
    throttled
}

/// The counter of the admissions the Backend did not confirm, shown from the start at zero: a node whose Backend
/// confirms every admission shows a flat line, not an absent metric.
fn unconfirmed_admissions_counter(registry: &mut Registry) -> Counter {
    let unconfirmed = Counter::default();
    registry.register(
        "ostrel_unconfirmed_admissions",
        "Admissions the Backend did not confirm and whose call may exist, which end INTERNAL with BACKEND_AMBIGUOUS",
        unconfirmed.clone(),
    );
    unconfirmed
}

fn quota_reservations_reclaimed_counter(registry: &mut Registry) -> Counter {
    let reclaimed = Counter::default();
    registry.register(
        "ostrel_quota_reservations_reclaimed",
        "Reservations of a quota that lapsed without a confirmation and whose call was never admitted, taken back",
        reclaimed.clone(),
    );
    reclaimed
}

/// What a node counts of the health of its Backend: the calls that failed, by shard and kind, and whether each
/// shard answered the last probe.
fn backend_health(
    registry: &mut Registry,
) -> (
    Family<MethodFailureLabels, Counter>,
    Family<ShardLabels, Gauge>,
) {
    let errors = Family::default();
    registry.register(
        "ostrel_backend_errors",
        "Backend method calls that failed",
        errors.clone(),
    );
    let up = Family::<ShardLabels, Gauge>::default();
    registry.register(
        "ostrel_backend_shard_up",
        "Whether a shard of the Backend answered this node's last probe (1) or did not (0)",
        up.clone(),
    );
    (errors, up)
}

fn open_gauges(registry: &mut Registry) -> (Family<ListenerLabels, Gauge>, Gauge) {
    let connections = Family::<ListenerLabels, Gauge>::default();
    registry.register(
        "ostrel_connections",
        "Connections open on a Listener of this node, or on its control port",
        connections.clone(),
    );
    let sessions = Gauge::default();
    registry.register(
        "ostrel_sessions",
        "Responder Sessions open on this node",
        sessions.clone(),
    );
    (connections, sessions)
}

/// The counters of what the end of an attempt led to: a redelivery and a retry.
fn led_to_counters(
    registry: &mut Registry,
) -> (
    Family<RedeliveryLabels, Counter>,
    Family<RetryLabels, Counter>,
) {
    let redeliveries = counters(
        registry,
        "ostrel_redeliveries",
        "Attempts queued again after the attempt that held them ended without an answer",
    );
    let retries = counters(
        registry,
        "ostrel_retries",
        "Attempts scheduled after the attempt retried ended or was stopped",
    );
    (redeliveries, retries)
}

/// The counters of a deprecated op's calls and of the items appended to streams.
fn auxiliary_counters(
    registry: &mut Registry,
) -> (Family<OpLabels, Counter>, Family<StreamItemLabels, Counter>) {
    let deprecated_calls = counters(
        registry,
        "ostrel_deprecated_calls",
        "Calls admitted to an op its contract deprecates",
    );
    let stream_items = counters(
        registry,
        "ostrel_stream_items",
        "Items appended to the channels of streams",
    );
    (deprecated_calls, stream_items)
}

/// The counters of where a dispatch of a call went: claimed for a registration of the node at once, or queued.
fn dispatch_counters(
    registry: &mut Registry,
) -> (Family<OpLabels, Counter>, Family<OpLabels, Counter>) {
    let local = counters(
        registry,
        "ostrel_dispatch_local",
        "Calls queued and claimed for a registration of this node in one Backend step",
    );
    let remote = counters(
        registry,
        "ostrel_dispatch_remote",
        "Calls queued for a claim, whether or not this node tried to claim them for a registration of its own",
    );
    (local, remote)
}

/// Every metric a node exposes. A node holds one, shared by everything that measures.
#[derive(Debug)]
pub struct Metrics {
    registry: Registry,
    group_label: bool,
    exemplars: bool,
    admission_duration: HistogramFamily<OpLabels>,
    deprecated_calls: Family<OpLabels, Counter>,
    dispatch_local: Family<OpLabels, Counter>,
    dispatch_remote: Family<OpLabels, Counter>,
    stream_items: Family<StreamItemLabels, Counter>,
    calls: Family<CallLabels, Counter>,
    dedup: Family<DedupLabels, Counter>,
    throttled: Family<ThrottleLabels, Counter>,
    call_duration: HistogramFamily<CallOutcomeLabels>,
    attempts: Family<AttemptLabels, Counter>,
    redeliveries: Family<RedeliveryLabels, Counter>,
    retries: Family<RetryLabels, Counter>,
    reaper_claims: Family<KindLabels, Counter>,
    reaper_passes: Family<KindLabels, Counter>,
    sweeper_passes: Family<KindLabels, Counter>,
    housekeeping: HousekeepingCounters,
    kms_requests: Family<KmsLabels, Counter>,
    backend_requests: HistogramFamily<MethodLabels>,
    backend_errors: Family<MethodFailureLabels, Counter>,
    backend_shard_up: Family<ShardLabels, Gauge>,
    registry_invalid_ops: Gauge,
    quota_reservations_reclaimed: Counter,
    connections: Family<ListenerLabels, Gauge>,
    listener_gauges: Mutex<BTreeMap<String, Gauge>>,
    sessions: Gauge,
    auth_failures: AuthFailures,
    token_throttles: Family<TokenThrottleLabels, Counter>,
    unconfirmed_admissions: Counter,
    pacing: PacingSeries,
    seat_refusals: Arc<SeatRefusalSeries>,
    cluster: ClusterSeries,
}

impl Metrics {
    /// `group_label` is `observability.metrics.group_label`: where it is false, `ostrel_attempts_total` has
    /// no `group` label.
    pub fn new(node: NodeId, group_label: bool, build: &BuildInfo<'_>) -> Self {
        let mut registry = Registry::with_labels(
            [(Cow::Borrowed("node"), Cow::Owned(node.to_string()))].into_iter(),
        );
        let calls = Family::default();
        let (dedup, throttled) = admission_counters(&mut registry);
        let call_duration =
            Family::new_with_constructor(call_duration_histogram as fn() -> DurationHistogram);
        let admission_duration =
            Family::new_with_constructor(request_duration_histogram as fn() -> DurationHistogram);
        let attempts = Family::default();
        let (redeliveries, retries) = led_to_counters(&mut registry);
        let (deprecated_calls, stream_items) = auxiliary_counters(&mut registry);
        let (dispatch_local, dispatch_remote) = dispatch_counters(&mut registry);
        let backend_requests =
            Family::new_with_constructor(request_duration_histogram as fn() -> DurationHistogram);
        let (backend_errors, backend_shard_up) = backend_health(&mut registry);
        let kms_requests = kms_counter(&mut registry);
        let registry_invalid_ops = registry_gauges(&mut registry, build);
        let quota_reservations_reclaimed = quota_reservations_reclaimed_counter(&mut registry);
        let (connections, sessions) = open_gauges(&mut registry);
        let auth_failures = auth_failures_counter(&mut registry);
        let token_throttles = token_throttle_counter(&mut registry);
        let unconfirmed_admissions = unconfirmed_admissions_counter(&mut registry);
        let pacing = PacingSeries::registered(&mut registry);
        let seat_refusals = Arc::new(SeatRefusalSeries::default());
        registry.register_collector(Box::new(Arc::clone(&seat_refusals)));

        registry.register(
            "ostrel_calls",
            "Calls that reached their final outcome",
            calls.clone(),
        );
        registry.register(
            "ostrel_call_duration_seconds",
            "Seconds from admission to the final outcome of a call",
            call_duration.clone(),
        );
        registry.register(
            "ostrel_admission_duration_seconds",
            "Seconds a node took to admit a call",
            admission_duration.clone(),
        );
        registry.register("ostrel_attempts", "Attempts that ended", attempts.clone());
        registry.register(
            "ostrel_backend_requests_seconds",
            "Seconds a Backend method call took",
            backend_requests.clone(),
        );
        let reaper_claims = counters(
            &mut registry,
            "ostrel_reaper_claims",
            "Due entries claimed by the reapers of this node",
        );
        let reaper_passes = counters(
            &mut registry,
            "ostrel_reaper_passes",
            "Passes of the reapers of this node that are over: the claim was answered and the entries it claimed were handled",
        );
        let sweeper_passes = counters(
            &mut registry,
            "ostrel_sweeper_passes",
            "Passes of the sweepers of this node that the Backend answered",
        );
        Self {
            housekeeping: HousekeepingCounters::registered(&mut registry),
            registry,
            group_label,
            admission_duration,
            deprecated_calls,
            dispatch_local,
            dispatch_remote,
            stream_items,
            calls,
            dedup,
            throttled,
            call_duration,
            attempts,
            redeliveries,
            retries,
            reaper_claims,
            reaper_passes,
            sweeper_passes,
            kms_requests,
            backend_requests,
            backend_errors,
            backend_shard_up,
            registry_invalid_ops,
            quota_reservations_reclaimed,
            connections,
            sessions,
            auth_failures,
            token_throttles,
            unconfirmed_admissions,
            pacing,
            seat_refusals,
            cluster: ClusterSeries::new(group_label),
            exemplars: false,
            listener_gauges: Mutex::default(),
        }
    }

    /// `observability.metrics.exemplars`: where it is true, the duration of a call whose trace is sampled
    /// carries its trace id as an exemplar of the `OpenMetrics` exposition.
    #[must_use]
    pub fn with_exemplars(mut self, on: bool) -> Self {
        self.exemplars = on;
        self
    }

    /// Whether `observability.metrics.exemplars` is on: only then is an `OpenMetrics` exposition served.
    pub fn exemplars_on(&self) -> bool {
        self.exemplars
    }

    /// The exemplar of an observation whose call has a sampled trace `trace_id`, when exemplars are on.
    fn exemplar_of(&self, trace_id: Option<&str>) -> Option<TraceLabels> {
        trace_id
            .filter(|_| self.exemplars)
            .map(|trace_id| TraceLabels {
                trace_id: trace_id.to_owned(),
            })
    }

    pub fn admission_observed(&self, op: &OpId, took: Duration) {
        self.admission_duration
            .get_or_create(&OpLabels { op: op.to_string() })
            .observe(took.as_secs_f64(), None, None);
    }

    pub fn deprecated_call_admitted(&self, op: &OpId) {
        self.deprecated_calls
            .get_or_create(&OpLabels { op: op.to_string() })
            .inc();
    }

    /// The seats whose refusals `ostrel_dispatch_local_refusals_total` shows from now on; the first call counts.
    pub fn counting_seat_refusals_of(&self, seats: Arc<LocalSeats>) {
        let _first = self.seat_refusals.seats.set(seats);
    }

    /// A call of `op` was queued and claimed for a registration of this node in one step. Both dispatch series of
    /// `op` show from now on, the one not counted at zero.
    pub fn dispatched_locally(&self, op: &OpId) {
        let labels = OpLabels { op: op.to_string() };
        let _remote = self.dispatch_remote.get_or_create(&labels);
        self.dispatch_local.get_or_create(&labels).inc();
    }

    /// A call of `op` was queued in a group's queue for a claim.
    pub fn dispatched_remotely(&self, op: &OpId) {
        let labels = OpLabels { op: op.to_string() };
        let _local = self.dispatch_local.get_or_create(&labels);
        self.dispatch_remote.get_or_create(&labels).inc();
    }

    /// An item was appended to a channel of a stream of `op`.
    pub fn stream_item_appended(&self, op: &OpId, direction: StreamDirection) {
        self.stream_items
            .get_or_create(&StreamItemLabels {
                op: op.to_string(),
                direction: match direction {
                    StreamDirection::Up => "up",
                    StreamDirection::Down => "down",
                },
            })
            .inc();
    }

    pub fn call_finished(&self, finished: &CallFinished) {
        let op = finished.op.to_string();
        let outcome = finished.outcome.as_str_name();
        self.calls
            .get_or_create(&CallLabels {
                op: op.clone(),
                exchange_pattern: finished.exchange_pattern.as_str_name(),
                outcome,
            })
            .inc();
        self.call_duration
            .get_or_create(&CallOutcomeLabels { op, outcome })
            .observe(
                finished.duration.as_secs_f64(),
                self.exemplar_of(finished.trace_id.as_deref()),
                None,
            );
    }

    /// A call the admission refused: it is counted under the outcome the caller got and has no duration, as it
    /// never ran.
    pub fn call_refused(&self, op: &OpId, exchange_pattern: ExchangePattern, outcome: OutcomeCode) {
        self.calls
            .get_or_create(&CallLabels {
                op: op.to_string(),
                exchange_pattern: exchange_pattern.as_str_name(),
                outcome: outcome.as_str_name(),
            })
            .inc();
    }

    /// The admissions now waiting in the node's queue.
    pub fn admission_queue_depth(&self, depth: usize) {
        self.pacing
            .queue_depth
            .set(i64::try_from(depth).unwrap_or(i64::MAX));
    }

    /// An admission left the node's queue, admitted or refused at its turn, after `waited`.
    pub fn admission_queue_waited(&self, waited: Duration) {
        self.pacing.queue_wait.observe(waited.as_secs_f64());
    }

    /// An admission the node refused before any Backend command, for `reason`.
    pub fn admission_refused(&self, reason: AdmissionRefusal) {
        self.pacing.refusals.of(reason).inc();
    }

    pub fn dedup_answered(&self, op: &OpId, result: DedupResult) {
        self.dedup
            .get_or_create(&DedupLabels {
                op: op.to_string(),
                result: result.label(),
            })
            .inc();
    }

    /// An admission try that the quota `quota` refused.
    pub fn throttled(&self, op: &OpId, quota: &str) {
        self.throttled
            .get_or_create(&ThrottleLabels {
                op: op.to_string(),
                quota: quota.to_owned(),
            })
            .inc();
    }

    pub fn retried(&self, retried: &Retried) {
        self.retries
            .get_or_create(&RetryLabels {
                op: retried.op.to_string(),
                outcome: retried.outcome.as_str_name(),
            })
            .inc();
    }

    pub fn redelivered(&self, redelivered: &Redelivered) {
        self.redeliveries
            .get_or_create(&RedeliveryLabels {
                op: redelivered.op.to_string(),
                group: self.group_label.then(|| redelivered.group.to_string()),
            })
            .inc();
    }

    pub fn attempt_ended(&self, ended: &AttemptEnded) {
        self.attempts
            .get_or_create(&AttemptLabels {
                op: ended.op.to_string(),
                group: self.group_label.then(|| ended.group.to_string()),
                outcome: ended.outcome.as_str_name(),
            })
            .inc();
    }

    /// A pass of the reaper of `kind` is over: its claim was answered and every entry it claimed was handled or
    /// left for its claim ttl, whether or not anything was due.
    pub fn reaper_pass_over(&self, kind: ExpiryKind) {
        self.reaper_passes
            .get_or_create(&KindLabels {
                kind: expiry_kind_label(kind),
            })
            .inc();
    }

    /// A pass of the sweeper of `kind` was answered, whether or not anything is left to delete.
    pub fn sweeper_pass_began(&self, kind: SweepKind) {
        self.sweeper_passes
            .get_or_create(&KindLabels {
                kind: sweep_kind_label(kind),
            })
            .inc();
    }

    /// Shows the series of housekeeping kind `kind` at zero, so a scrape lists the counters before any kind has
    /// failed.
    pub fn housekeeping_kind_known(&self, kind: &str) {
        let labels = HousekeepingKindLabels {
            kind: kind.to_owned(),
        };
        let _restarts = self.housekeeping.restarts.get_or_create(&labels);
        let _given_up = self.housekeeping.given_up.get_or_create(&labels);
    }

    /// The loop of housekeeping kind `kind` panicked and was started again.
    pub fn housekeeping_restarted(&self, kind: &str) {
        self.housekeeping
            .restarts
            .get_or_create(&HousekeepingKindLabels {
                kind: kind.to_owned(),
            })
            .inc();
    }

    /// The loop of housekeeping kind `kind` is not started again: it panicked too often, or it ended while the
    /// node served.
    pub fn housekeeping_given_up(&self, kind: &str) {
        self.housekeeping
            .given_up
            .get_or_create(&HousekeepingKindLabels {
                kind: kind.to_owned(),
            })
            .inc();
    }

    /// One request to the key service ended as `outcome`, which a retry of the same need counts again.
    pub fn kms_requested(&self, operation: &'static str, outcome: &'static str) {
        self.kms_requests
            .get_or_create(&KmsLabels { operation, outcome })
            .inc();
    }

    /// `entries` due entries of `kind` were claimed by one pass; a pass that claimed none adds nothing.
    #[expect(
        clippy::expect_used,
        reason = "a count of entries held in memory is at most isize::MAX, which a u64 holds"
    )]
    pub fn reaper_claimed(&self, kind: ExpiryKind, entries: usize) {
        if entries > 0 {
            self.reaper_claims
                .get_or_create(&KindLabels {
                    kind: expiry_kind_label(kind),
                })
                .inc_by(u64::try_from(entries).expect("a usize fits a u64"));
        }
    }

    /// One Backend method call, answered by `shard` ("all" for the Backend as one), that took `took` and, where
    /// it failed, why.
    pub fn backend_request(
        &self,
        shard: &str,
        method: &'static str,
        took: Duration,
        failure: Option<&BackendError>,
    ) {
        self.backend_requests
            .get_or_create(&MethodLabels {
                shard: shard.to_owned(),
                method,
            })
            .observe(took.as_secs_f64(), None, None);
        if let Some(error) = failure {
            self.backend_errors
                .get_or_create(&MethodFailureLabels {
                    shard: shard.to_owned(),
                    method,
                    kind: failure_kind(error),
                })
                .inc();
        }
    }

    /// Whether `shard` answered the node's last probe.
    pub fn set_backend_shard_up(&self, shard: &str, up: bool) {
        self.backend_shard_up
            .get_or_create(&ShardLabels {
                shard: shard.to_owned(),
            })
            .set(i64::from(up));
    }

    /// The count of the connections open on `listener`, which shows as a series at zero from now on.
    pub fn connections_on(&self, listener: &str) -> OpenCount {
        let gauge = self.connections.get_or_create_owned(&ListenerLabels {
            listener: listener.to_owned(),
        });
        self.listener_gauges
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(listener.to_owned(), gauge.clone());
        OpenCount::of(gauge)
    }

    /// The connections open on every Listener and the control port of this node, in all.
    pub fn open_connections(&self) -> u64 {
        self.listener_gauges
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .map(|gauge| u64::try_from(gauge.get()).unwrap_or_default())
            .sum()
    }

    /// The handle every surface that refuses a credential counts its refusals through.
    pub fn auth_failures(&self) -> AuthFailures {
        self.auth_failures.clone()
    }

    /// A limit of the token endpoint refused a token request.
    pub fn token_request_throttled(&self, throttled: Throttled<'_>) {
        self.token_throttles
            .get_or_create(&TokenThrottleLabels::of(throttled))
            .inc();
    }

    /// An admission the Backend did not confirm ended `INTERNAL` with `BACKEND_AMBIGUOUS`. Its call may exist and is
    /// counted in `ostrel_calls_total` when it ends, so it is counted here and nowhere else.
    pub fn admission_unconfirmed(&self) {
        self.unconfirmed_admissions.inc();
    }

    /// The count of the Responder Sessions open on this node.
    pub fn sessions(&self) -> OpenCount {
        OpenCount::of(self.sessions.clone())
    }

    /// Shows the cluster's counts as the four sampled gauges, replacing what was shown.
    pub(crate) fn show_cluster_counts(&self, counts: &ClusterCounts) {
        self.cluster.show(counts);
    }

    /// Shows none of the four sampled gauges.
    pub(crate) fn hide_cluster_counts(&self) {
        self.cluster.hide();
    }

    /// `count` more reservations of a quota were taken back.
    pub fn quota_reservations_reclaimed(&self, count: u64) {
        self.quota_reservations_reclaimed.inc_by(count);
    }

    #[expect(
        clippy::expect_used,
        reason = "a count of ops held in memory is at most isize::MAX, which an i64 holds"
    )]
    pub fn set_registry_invalid_ops(&self, count: usize) {
        self.registry_invalid_ops
            .set(i64::try_from(count).expect("a usize count of in-memory ops fits an i64"));
    }

    #[expect(
        clippy::expect_used,
        reason = "encoding into a String cannot fail: the only error an encoder reports is its writer's, and a String's never fails"
    )]
    pub fn render_openmetrics(&self) -> String {
        let mut exposition = String::new();
        text::encode_registry(&mut exposition, &self.registry).expect("a String takes every write");
        self.cluster
            .render_openmetrics_into(&mut exposition)
            .expect("a String takes every write");
        text::encode_eof(&mut exposition).expect("a String takes every write");
        exposition
    }

    #[expect(
        clippy::expect_used,
        reason = "encoding into a String cannot fail: the only error an encoder reports is its writer's, and a String's never fails"
    )]
    pub fn render(&self) -> String {
        let mut exposition = String::new();
        prometheus_text::encode(&mut exposition, &self.registry)
            .expect("a String takes every write");
        self.cluster
            .render_into(&mut exposition)
            .expect("a String takes every write");
        exposition
    }
}

pub fn sweep_kind_label(kind: SweepKind) -> &'static str {
    match kind {
        SweepKind::Calls => "calls",
        SweepKind::Results => "results",
        SweepKind::Dedup => "dedup",
        SweepKind::Streams => "streams",
        SweepKind::Registrations => "registrations",
        SweepKind::Nodes => "nodes",
        SweepKind::Revisions => "revisions",
        SweepKind::Deks => "deks",
        SweepKind::Audit => "audit",
        SweepKind::Quotas => "quotas",
    }
}

pub fn expiry_kind_label(kind: ExpiryKind) -> &'static str {
    match kind {
        ExpiryKind::NodeLease => "node_lease",
        ExpiryKind::Dispatch => "dispatch",
        ExpiryKind::AttemptLease => "attempt_lease",
        ExpiryKind::AttemptTimeout => "attempt_timeout",
        ExpiryKind::Progress => "progress",
        ExpiryKind::StopGrace => "stop_grace",
        ExpiryKind::Queue => "queue",
        ExpiryKind::Wait => "wait",
        ExpiryKind::RetryDue => "retry_due",
        ExpiryKind::CallDeadline => "call_deadline",
        ExpiryKind::StreamIdle => "stream_idle",
    }
}

fn failure_kind(error: &BackendError) -> &'static str {
    match error {
        BackendError::NotExecuted { .. } => "not_executed",
        BackendError::Ambiguous { .. } => "ambiguous",
        BackendError::Conflict { .. } => "conflict",
        BackendError::Invalid { .. } => "invalid",
        BackendError::Internal { .. } => "internal",
    }
}

#[cfg(test)]
#[path = "metrics_test.rs"]
mod metrics_test;

/// What a node counts of its housekeeping loops, by their names.
#[derive(Debug)]
struct HousekeepingCounters {
    restarts: Family<HousekeepingKindLabels, Counter>,
    given_up: Family<HousekeepingKindLabels, Counter>,
}

impl HousekeepingCounters {
    fn registered(registry: &mut Registry) -> Self {
        let counters = Self {
            restarts: Family::default(),
            given_up: Family::default(),
        };
        registry.register(
            "ostrel_housekeeping_restarts",
            "Times a reaper kind or sweeper family of this node was started again after it panicked",
            counters.restarts.clone(),
        );
        registry.register(
            "ostrel_housekeeping_given_up",
            "Reaper kinds and sweeper families this node gave up: they panicked too often or ended while the node served",
            counters.given_up.clone(),
        );
        counters
    }
}
