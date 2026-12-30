//! The admission of a call: the steps of the call lifecycle that decide whether a call runs, and the
//! policy snapshot the call carries.

pub mod admit_retry;
pub mod authentication;
pub mod backend_confirmation;
pub mod caller;
pub mod caller_options;
pub mod custom_metadata;
pub mod field_bounds;
pub mod idempotency_key;
mod joined_call;
pub mod op_expressions;
pub mod op_resolution;
pub mod pacing;
pub mod rejection;
pub mod request_hash;
pub mod request_payload;
mod sealing;
pub mod stream_opening;
mod user_identity;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use ostrel_auth::authz::{CallRuleCache, GroupTargetCache};
use ostrel_auth::cel::CelCompiler;
use ostrel_backend::Backend;
pub use ostrel_backend::types::GroupLimits;
use ostrel_backend::types::{
    Admission, DedupRecordState, DedupSpec, ForwardedToken, InstancePreference, NewCall,
    RevisionNumber, SpanId, StreamDirection,
};
use ostrel_config::{HousekeepingConfig, ListenerConfig, MetadataConfig, QuotaConfig};
use ostrel_gateway_proto::identifiers::{CallId, GroupName, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, Identity, TraceContext};
use ostrel_gateway_proto::ostrel::group_selection;
use ostrel_proto::ostrel::internal::v1::{
    CallMetadata, CallRecordInit, ForwardBlob, PolicySnapshot,
};
use ostrel_registry::latest_revisions::{LatestRevisions, LoadedOp};
use ostrel_registry::op_policy::{EffectiveOpPolicy, EffectiveStream};
use ostrel_values::{NodeId, Ts};
use prost::Message as _;
use prost_reflect::DynamicMessage;

use crate::admission::admit_retry::{
    ADMIT_TRIES, ADMIT_TRY_FLOOR, AdmissionRetry, AdmitAnswer, AdmitFailure, AdmitRetryBudget,
    BACKOFF_FLOOR, admit_through,
};
use crate::admission::backend_confirmation::Verdict;
use crate::admission::caller::{Caller, CallerAuth, identify_caller};
use crate::admission::caller_options::{
    CallOptions, TightenedPolicy, match_target_group, milliseconds, tighten_caller_options,
    tightened_policy,
};
use crate::admission::custom_metadata::validate_metadata;
use crate::admission::idempotency_key::{IdempotencyKey, key_of_call, require_key};
use crate::admission::joined_call::JoinedValues;
use crate::admission::op_expressions::{
    CallContext, authorize_call, resolve_scope, resolve_target,
};
use crate::admission::op_resolution::{ResolvedOp, check_listener_support, resolve_op};
use crate::admission::rejection::{AdmissionError, Rejection};
use crate::admission::request_hash::request_hash;
use crate::admission::request_payload::{ItemChecks, validate_first_item, validate_request};
use crate::admission::stream_opening::{
    OpeningFailed, StreamOpening, Window, first_item_limit, request_reader,
};
use crate::admission::user_identity::{UserKey, user_identity};
use crate::auth_failures::AuthSurface;
use crate::call_log::{CallLogContext, LogTrace};
use crate::capabilities::{Party, StreamsCapability, require_streams};
use crate::dispatch::DispatchPlan;
use crate::dispatch::dispatchable_call::preference_for;
use crate::dispatch::retry_timers::RetryTimers;
use crate::dispatch::{DispatchableCall, Dispatcher, GroupDraw, GroupSelection, Waiters};
use crate::json_transcoding::json_to_protobuf;
use crate::local_seats::LocalSeats;
use crate::metrics::{AdmissionRefusal, DedupResult, Metrics};
use crate::node_clock::{BackendTimeOutOfRange, NodeClock, instant_after, system_time};
use crate::payload_log::{PayloadLine, log_payload, shown};
use crate::payload_seal::PayloadSeal;
use crate::policy_snapshot::policy_snapshot;
use crate::quotas::applied::{AppliedQuota, exact_checks, resolve_quotas};
use crate::quotas::definition::{QuotaTerms, applicable_quotas};
use crate::quotas::local::{LocalAdmitError, LocalQuotas};
use crate::retry_decision::BackoffDraw;
use crate::span_id_draw::SpanIdDraw;
use crate::spans::admit::call_link_of;
use crate::spans::admit::{self, AdmitEnd, AdmitTrace};
use crate::spans::{AdmitSpans, SpanLink};
use crate::stream_items::{ItemJudge, ItemRules, Sender};
use crate::stream_seal::{ChannelPlace, StreamSealer};
use crate::trace_context::TraceId;

/// The user token of a call whose effective Op Policy forwards it: the one the caller presented, none for a call
/// with no user.
fn forwarded_token(
    snapshot: &PolicySnapshot,
    request: &AdmissionRequest,
) -> Option<ForwardedToken> {
    if !snapshot.forward_token {
        return None;
    }
    request
        .user_token
        .as_deref()
        .filter(|token| !token.is_empty())
        .map(|token| ForwardedToken::new(Bytes::copy_from_slice(token.as_bytes())))
}

/// How the bytes of a request payload spell the request message.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PayloadForm {
    /// The protobuf encoding, which is what a Responder is given.
    #[default]
    Protobuf,
    /// The canonical JSON of the message, which the admission turns into protobuf by the descriptors of the
    /// revision it resolves, so that a call is read under the one revision whichever edge it came by.
    Json,
}

/// A call as the edge hands it to the core.
#[derive(Clone)]
pub struct AdmissionRequest {
    pub op: String,
    pub listener: ListenerConfig,
    /// The caller's access token.
    pub client_token: Option<String>,
    pub user_token: Option<String>,
    pub payload: Option<Vec<u8>>,
    /// What the bytes of `payload` are.
    pub payload_form: PayloadForm,
    /// The request message type the caller says it sends.
    pub type_name: Option<String>,
    pub metadata: BTreeMap<String, String>,
    pub options: CallOptions,
    /// The node that admits the call.
    pub node_id: NodeId,
    pub trace: TraceContext,
    /// Whether the caller lists the `streams` capability.
    pub streams: StreamsCapability,
}

/// What the admission of one request learned that its span, its metrics and the opening of its streams need
/// even where it was refused or answers before them.
#[derive(Default)]
struct AdmitTrail {
    resolved: Option<OpLabels>,
    opening: Option<StreamOpening>,
    /// The caller, once the admission identified it: a refusal after that still says whose request it was.
    caller: Option<Caller>,
    /// The call span of the call an attached request joined, from the record the attach read.
    link: Option<SpanLink>,
}

/// A call the Backend admitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdmittedCall {
    pub call_id: CallId,
    pub op: OpId,
    pub revision: u32,
    /// The Backend time the call was admitted at, from which its deadline and its `Dispatch` watchdog are due.
    pub admitted_at: Ts,
    pub deadline: Ts,
    pub effective_timeout: Duration,
    pub effective_wait_for_responder: Duration,
    pub effective_max_attempts: u32,
    pub effective_attempt_timeout: Option<Duration>,
    /// Whether the call joined an existing one by its idempotency key: `call_id` is then the call it joined,
    /// `deadline` is this caller's own, and nothing was admitted or dispatched for it.
    pub attached: bool,
    pub deprecated: bool,
    /// How the group of the call is chosen, with the group a TARGETED op pinned it to.
    pub selection: GroupSelection,
    /// The instance labels the call prefers its claimer to carry, none for a call that names none.
    pub prefer: Option<InstancePreference>,
    /// How many attempts of the op each group may run at once, which group selection weighs.
    pub group_limits: GroupLimits,
    /// Whether the call this admission created is unicast or a Broadcast with its collect rule. A caller that
    /// joined a call created nothing, and its attachment learns the kind of the call it joined by reading it.
    pub plan: DispatchPlan,
    /// What the op's exchange pattern is, which says the directions a caller may send items on.
    pub exchange_pattern: ExchangePattern,
    /// What the channel the caller sends on was granted when the call was opened, which is what the caller
    /// counts its credit from. None for a call whose pattern has no such channel and for one that joined a call.
    pub up_window: Option<Window>,
    /// The judge of the items the caller sends after the call is admitted, which counts the first item the header
    /// carried. None for a call whose pattern has no such channel and for one that joined a call.
    pub up_judge: Option<ItemJudge>,
    /// The trace of the call as its record stores it, and the call's own span in it, which every line of the
    /// call carries. None where the call has no usable trace context.
    pub log_trace: Option<LogTrace>,
    /// The tenant of the caller, which the items of the call's channels are bound to.
    pub tenant: String,
    /// Whether the op encrypts its payloads, which the items of the call's channels follow.
    pub encrypt_payloads: bool,
}

impl AdmittedCall {
    /// What the items of the call's channels are sealed and opened under.
    pub fn stream_place(&self) -> ChannelPlace {
        ChannelPlace {
            call_id: self.call_id,
            op: self.op.clone(),
            tenant: self.tenant.clone(),
            encrypt_payloads: self.encrypt_payloads,
            deadline: self.deadline,
        }
    }
}

/// The admission pipeline of a node: the steps a call passes, in order.
pub struct AdmissionPipeline<'a> {
    backend: &'a dyn Backend,
    latest: &'a LatestRevisions,
    clock: &'a NodeClock,
    auth: CallerAuth,
    cel: &'a CelCompiler,
    metadata: MetadataConfig,
    housekeeping: HousekeepingConfig,
    cluster_quotas: Vec<QuotaConfig>,
    local_quotas: LocalQuotas,
    node_id: NodeId,
    metrics: Option<Arc<Metrics>>,
    waiters: Option<&'a Waiters>,
    backoff: BackoffDraw<'a>,
    span_ids: SpanIdDraw<'a>,
    retries: RetryTimers,
    spans: Option<AdmitSpans>,
    seal: Arc<PayloadSeal>,
    seats: Option<(Arc<LocalSeats>, Duration)>,
    call_rules: Arc<CallRuleCache>,
    group_targets: Arc<GroupTargetCache>,
    refusals: ostrel_auth::user_auth::RefusalLog,
    confirmation: Option<backend_confirmation::BackendConfirmation>,
    pacing: Option<pacing::AdmissionPacing>,
}

impl<'a> AdmissionPipeline<'a> {
    #[expect(
        clippy::too_many_arguments,
        reason = "the pipeline holds every part of the node's configuration that admission needs"
    )]
    pub fn new(
        backend: &'a dyn Backend,
        latest: &'a LatestRevisions,
        clock: &'a NodeClock,
        auth: &CallerAuth,
        cel: &'a CelCompiler,
        metadata: &MetadataConfig,
        housekeeping: &HousekeepingConfig,
        cluster_quotas: &[QuotaConfig],
        node_id: NodeId,
    ) -> Self {
        Self {
            backend,
            latest,
            clock,
            auth: auth.clone(),
            cel,
            metadata: metadata.clone(),
            housekeeping: housekeeping.clone(),
            cluster_quotas: cluster_quotas.to_vec(),
            local_quotas: LocalQuotas::default(),
            node_id,
            metrics: None,
            waiters: None,
            backoff: BackoffDraw::UNIFORM,
            span_ids: SpanIdDraw::RANDOM,
            retries: RetryTimers::disconnected(),
            spans: None,
            seal: Arc::new(PayloadSeal::disabled()),
            seats: None,
            call_rules: Arc::new(CallRuleCache::with_capacity(0)),
            group_targets: Arc::new(GroupTargetCache::with_capacity(0)),
            refusals: ostrel_auth::user_auth::RefusalLog::silent(),
            confirmation: None,
            pacing: None,
        }
    }

    /// A call this pipeline dispatches to a group one of `seats` serves is claimed for that seat in the same
    /// Backend step, under a lease of `lease_ttl`.
    #[must_use]
    pub fn dispatching_locally(self, seats: Arc<LocalSeats>, lease_ttl: Duration) -> Self {
        Self {
            seats: Some((seats, lease_ttl)),
            ..self
        }
    }

    /// The contract `authz.call` rules this pipeline evaluates are compiled once per revision and request type
    /// into `cache`, which a node shares among its pipelines.
    #[must_use]
    pub fn caching_programs_in(mut self, cache: Arc<CallRuleCache>) -> Self {
        self.call_rules = cache;
        self
    }

    /// The contract group target expressions this pipeline evaluates are compiled once per revision and request
    /// type into `cache`, which a node shares among its pipelines.
    #[must_use]
    pub fn caching_targets_in(mut self, cache: Arc<GroupTargetCache>) -> Self {
        self.group_targets = cache;
        self
    }

    /// The protected fields of each call this pipeline admits are enveloped by `seal` before the Backend is
    /// written.
    #[must_use]
    pub fn sealing_by(mut self, seal: Arc<PayloadSeal>) -> Self {
        self.seal = seal;
        self
    }

    /// The admissions this pipeline refuses because the Backend does not confirm them are said in the node's log
    /// as `refusals` allows, which a node shares among its pipelines.
    #[must_use]
    pub fn saying_refusals_by(mut self, refusals: ostrel_auth::user_auth::RefusalLog) -> Self {
        self.refusals = refusals;
        self
    }

    /// The admissions this pipeline sends to the Backend are held back while `confirmation` says the Backend
    /// does not confirm them, which a node shares among its pipelines.
    #[must_use]
    pub fn refusing_while_unconfirmed_by(
        mut self,
        confirmation: backend_confirmation::BackendConfirmation,
    ) -> Self {
        self.confirmation = Some(confirmation);
        self
    }

    /// The admissions this pipeline sends to the Backend are paced by `pacing`: a bounded queue and a cap on the
    /// admissions in flight, which a node shares among its pipelines. Nothing else the node sends to the Backend
    /// passes through it.
    #[must_use]
    pub fn paced_by(mut self, pacing: pacing::AdmissionPacing) -> Self {
        self.pacing = Some(pacing);
        self
    }

    /// The pipeline records what it admits in `metrics`: how long each admission took, and which calls
    /// went to a deprecated op.
    #[must_use]
    pub fn measured_by(mut self, metrics: Arc<Metrics>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    /// Each admission this pipeline answers is described as an `ostrel.admit` span handed to `spans`, and a call
    /// whose caller named no trace is stored in one the admission starts.
    #[must_use]
    pub fn describing_admissions_by(mut self, spans: AdmitSpans) -> Self {
        self.spans = Some(spans);
        self
    }

    /// The retries of the calls this pipeline dispatches are drawn with `backoff`, as every other caller of the
    /// retry rule on the node draws its own.
    #[must_use]
    pub fn backing_off_by(mut self, backoff: BackoffDraw<'a>) -> Self {
        self.backoff = backoff;
        self
    }

    /// The retries of the calls this pipeline dispatches are handed to `retries`, which a node's timers serve.
    #[must_use]
    pub fn arming_retries_on(mut self, retries: RetryTimers) -> Self {
        self.retries = retries;
        self
    }

    /// The span id of each call this pipeline admits is drawn with `span_ids`.
    #[must_use]
    pub fn drawing_span_ids_by(mut self, span_ids: SpanIdDraw<'a>) -> Self {
        self.span_ids = span_ids;
        self
    }

    /// The draw the retries of the calls this pipeline dispatches follow.
    pub fn backoff(&self) -> BackoffDraw<'a> {
        self.backoff
    }

    /// A call this pipeline makes wait gets a waiter in `waiters`.
    #[must_use]
    pub fn holding_waiters(mut self, waiters: &'a Waiters) -> Self {
        self.waiters = Some(waiters);
        self
    }

    /// The time on the node's local clock since `started`.
    fn since(&self, started: Ts) -> Duration {
        admit_retry::spent_between(started, self.clock.local_now())
    }

    /// Admits the call, or ends it with the outcome of the step that refused it.
    pub async fn admit(&self, request: AdmissionRequest) -> Result<AdmittedCall, AdmissionError> {
        self.admit_identified(request)
            .await
            .map(|(_caller, admitted)| admitted)
    }

    /// Admits the call as [`AdmissionPipeline::admit`] does, with the caller the admission identified. The edge
    /// acts for that caller, so a call that is recorded never depends on reading the caller's tokens again.
    pub async fn admit_identified(
        &self,
        request: AdmissionRequest,
    ) -> Result<(Caller, AdmittedCall), AdmissionError> {
        let started = self.clock.local_now();
        let mut request = request;
        let traced = self.spans.as_ref().map(|spans| {
            let (trace, stored) = admit::begin(&request.trace, &self.span_ids, spans.sampling());
            request.trace = stored;
            (spans, trace, self.clock.backend_now())
        });
        let mut trail = AdmitTrail::default();
        let answered = Box::pin(self.admit_call(&request, &mut trail)).await;
        let took = self.since(started);
        let (caller, admitted) = match answered {
            Ok(identified) => identified,
            Err(refusal) => {
                if let Some((spans, trace, began)) = &traced {
                    let outcome = refusal.outcome();
                    self.admission_described(
                        spans,
                        trace,
                        *began,
                        &AdmitEnd {
                            op: trail
                                .resolved
                                .as_ref()
                                .map(|labels| (&labels.op, labels.exchange_pattern)),
                            call_id: None,
                            outcome: Some(&outcome),
                            caller: trail.caller.as_ref(),
                            link: None,
                        },
                    );
                }
                self.backend_refusal_observed(&refusal);
                self.refusal_observed(&request, trail.resolved, &refusal, took);
                return Err(refusal);
            }
        };
        if let Some((spans, trace, began)) = &traced {
            self.admission_described(
                spans,
                trace,
                *began,
                &AdmitEnd {
                    op: Some((&admitted.op, admitted.exchange_pattern)),
                    call_id: Some(admitted.call_id),
                    outcome: None,
                    caller: Some(&caller),
                    link: trail.link,
                },
            );
        }
        if let Some(metrics) = &self.metrics {
            metrics.admission_observed(&admitted.op, took);
            if admitted.deprecated {
                metrics.deprecated_call_admitted(&admitted.op);
            }
        }
        if !admitted.attached {
            if let Some(opening) = trail.opening {
                self.open_streams(&opening, admitted.call_id).await?;
                if opening.appends_a_first_item()
                    && let Some(metrics) = &self.metrics
                {
                    metrics.stream_item_appended(&admitted.op, StreamDirection::Up);
                }
            }
            self.dispatch(&admitted).await;
        }
        Ok((caller, admitted))
    }

    /// Hands the span of an admission that answered now.
    fn admission_described(
        &self,
        spans: &AdmitSpans,
        trace: &AdmitTrace,
        began: Result<Ts, BackendTimeOutOfRange>,
        end: &AdmitEnd<'_>,
    ) {
        match (began, self.clock.backend_now()) {
            (Ok(start), Ok(finished)) => spans.finished(trace, end, start, finished),
            (Err(error), _) | (_, Err(error)) => {
                tracing::warn!(%error, "an admission is not described: Backend time is out of range");
            }
        }
    }

    /// Counts an admission the Backend did not confirm, and says in the log, at most once in the interval of the
    /// node's refusal log, that this node refuses admissions because it does not.
    fn backend_refusal_observed(&self, refusal: &AdmissionError) {
        if !matches!(
            refusal,
            AdmissionError::Unavailable
                | AdmissionError::BackendNotConfirming
                | AdmissionError::BackendAmbiguous { .. }
        ) {
            return;
        }
        if let (Some(metrics), AdmissionError::BackendAmbiguous { .. }) = (&self.metrics, refusal) {
            metrics.admission_unconfirmed();
        }
        if let Some(refusals_not_said) = self.refusals.backend_unconfirmed() {
            tracing::warn!(
                refusals_not_said,
                "admissions are refused: the Backend does not confirm them"
            );
        }
    }

    /// Observes the admission `refusal` ended and, where the call may not exist, counts it under the outcome
    /// the caller gets. Only an op a contract registers is a label: any other name was minted by the caller. The
    /// op is the one the admission resolved; a refusal before that resolves it again, as no revision can have
    /// changed what it names meanwhile.
    fn refusal_observed(
        &self,
        request: &AdmissionRequest,
        resolved: Option<OpLabels>,
        refusal: &AdmissionError,
        took: Duration,
    ) {
        let Some(metrics) = &self.metrics else {
            return;
        };
        let labels = match resolved {
            Some(labels) => labels,
            None => match resolve_op(self.latest, &request.op, &request.listener) {
                Ok(op) => OpLabels::of(&op),
                Err(_unregistered) => return,
            },
        };
        metrics.admission_observed(&labels.op, took);
        if let Some(outcome) = refusal.counted_outcome() {
            metrics.call_refused(&labels.op, labels.exchange_pattern, outcome);
        }
    }

    /// One try of the admission of a call of `op`: the quotas of this node, then the Backend. A quota that refuses
    /// the try is counted.
    async fn admission_try(
        &self,
        op: &OpId,
        quotas: &[AppliedQuota],
        call: NewCall,
    ) -> Result<Admission, LocalAdmitError> {
        let answered = self
            .local_quotas
            .admit(self.backend, self.clock, quotas, call)
            .await;
        if let Some(metrics) = &self.metrics
            && let Ok(Admission::Throttled { quota, .. }) = &answered
        {
            metrics.throttled(op, quota);
        }
        answered
    }

    fn dedup_observed(&self, op: &OpId, answer: AdmitAnswer, claims_key: bool) {
        if let Some(metrics) = &self.metrics
            && let Some(result) = dedup_result(answer, claims_key)
        {
            metrics.dedup_answered(op, result);
        }
    }

    /// Opens the channels of the streaming call the Backend admitted. A call whose channels are not open is
    /// never dispatched by this node; the call itself stays admitted, and its caller is told, as for any
    /// admission the Backend did not confirm, that it may exist.
    async fn open_streams(
        &self,
        opening: &StreamOpening,
        call_id: CallId,
    ) -> Result<(), AdmissionError> {
        let Err(error) = opening.open(self.backend, call_id).await else {
            return Ok(());
        };
        tracing::error!(%call_id, %error, "the channels of an admitted streaming call were not opened");
        let refusal = match error {
            OpeningFailed::Backend(_unconfirmed) => AdmissionError::BackendAmbiguous { call_id },
            OpeningFailed::FirstItemRefused(_refused) => {
                AdmissionError::BackendContradicted { call_id }
            }
        };
        self.backend_refusal_observed(&refusal);
        Err(refusal)
    }

    /// Dispatches the call the Backend admitted, as the reaper of its `Dispatch` watchdog does for a call whose
    /// node did not. A dispatch that fails leaves the call admitted and its watchdog entry in place, so the
    /// caller is still accepted and a reaper on any node finishes the dispatch.
    async fn dispatch(&self, admitted: &AdmittedCall) {
        let dispatcher = Dispatcher::new(
            self.backend,
            self.clock,
            self.node_id,
            &self.housekeeping,
            GroupDraw::UNIFORM,
        )
        .backing_off_by(self.backoff)
        .drawing_span_ids_by(self.span_ids)
        .arming_retries_on(self.retries.clone());
        let dispatcher = match &self.seats {
            Some((seats, lease_ttl)) => dispatcher.dispatching_locally(seats, *lease_ttl),
            None => dispatcher,
        };
        let dispatcher = match &self.metrics {
            Some(metrics) => dispatcher.counting_in(metrics),
            None => dispatcher,
        };
        let dispatcher = match self.waiters {
            Some(waiters) => dispatcher.holding(waiters),
            None => dispatcher,
        };
        let result = match DispatchableCall::admitted(admitted) {
            Ok(call) => dispatcher.dispatch(&call).await,
            Err(not_dispatchable) => Err(not_dispatchable.into()),
        };
        if let Err(error) = result {
            tracing::warn!(
                call_id = %admitted.call_id,
                %error,
                "the call was admitted and not dispatched; its watchdog dispatches it"
            );
        }
    }

    async fn identify(
        &self,
        request: &AdmissionRequest,
        now: std::time::SystemTime,
    ) -> Result<Caller, Rejection> {
        let identified = identify_caller(
            &request.listener,
            request.client_token.as_deref(),
            request.user_token.as_deref(),
            &self.auth,
            now,
        )
        .await;
        match (&self.metrics, identified) {
            (Some(metrics), Err(rejection)) => Err(metrics
                .auth_failures()
                .rejected(AuthSurface::of_listener(request.listener.kind), rejection)),
            (_, identified) => identified,
        }
    }

    fn quotas_of(
        &self,
        op: &OpId,
        policy: &EffectiveOpPolicy,
        context: &CallContext<'_>,
    ) -> Result<Vec<AppliedQuota>, Rejection> {
        let quotas = applicable_quotas(op, policy, &self.cluster_quotas)
            .map_err(Rejection::QuotaDefinition)?;
        resolve_quotas(&quotas, context, self.cel)
    }

    async fn admit_call(
        &self,
        request: &AdmissionRequest,
        trail: &mut AdmitTrail,
    ) -> Result<(Caller, AdmittedCall), AdmissionError> {
        let admitted_at = self
            .clock
            .backend_now()
            .map_err(|_out_of_range| Rejection::DeadlineUnrepresentable)?;
        let now = system_time(self.clock.local_wall_now());
        field_bounds::trace_context(&request.trace).map_err(Rejection::from)?;
        let caller = self.identify(request, now).await?;
        trail.caller = Some(caller.clone());
        let op = resolve_op(self.latest, &request.op, &request.listener)?;
        trail.resolved = Some(OpLabels::of(&op));
        check_listener_support(&op, &request.listener)?;
        require_streams(request.streams, Party::Caller, op.exchange_pattern)
            .map_err(Rejection::from)?;
        let transcoded = transcoded_request(&op, request)?;
        let request = transcoded.as_ref().unwrap_or(request);
        let payload = checked_payload(&op, request, self.cel)?;
        let metadata =
            validate_metadata(&request.metadata, &self.metadata).map_err(Rejection::from)?;
        let context = CallContext {
            op: &op.id,
            caller: &caller,
            request: &payload,
            now,
        };
        self.authorize(&op.policy, &context)?;
        let tightened = tighten_caller_options(&op.policy, &request.options)?;
        let key = call_key(&op, &payload, &tightened)?;
        let policy = tightened_policy(&op.policy, &tightened);
        let snapshot = policy_snapshot(&policy, op.exchange_pattern)
            .map_err(Rejection::PolicyUnrepresentable)?;
        let deadline = deadline(admitted_at, tightened.timeout)?;
        let scope = resolve_scope(&policy, &caller, &op.id, self.cel)?;
        let claim = Claim::of(key, &scope, &payload)?;
        let selection = self.selection(&policy, &context, &tightened)?;
        let quotas = self.quotas_of(&op.id, &policy, &context)?;
        let group_limits = group_limits_of(&snapshot)?;
        trail.opening = opening_of(&op, &policy.stream, request);
        let call_id = call_id_for(claim.as_ref());
        let plan = plan_of(call_id, &snapshot)?;
        let mut new_call = self.new_call(
            request,
            &op,
            &caller,
            &snapshot,
            &metadata,
            scope,
            call_id,
            tightened.timeout,
            &selection,
            claim.as_ref(),
        );
        self.seal_new_call(&mut new_call, &op, trail.opening.as_mut(), deadline)
            .await?;
        new_call.quotas = exact_checks(&quotas);
        let answer = self
            .admit_with_retries(&op, &quotas, &new_call, &snapshot, deadline)
            .await?;
        self.dedup_observed(&op.id, answer, claim.is_some());
        let (admitted_at, deadline) = answer.times().unwrap_or((admitted_at, deadline));
        let waits_on = self.joined(answer, call_id, &op).await?;
        if snapshot.log_payloads && !matches!(waits_on, WaitsOn::Joined(_)) {
            log_request_payload(&op, &caller, request, &payload, call_id, new_call.span_id);
        }
        let admitted = AdmittedCall {
            call_id: waits_on.call_id(),
            op: op.id.clone(),
            revision: op.revision.meta().revision.get(),
            admitted_at,
            deadline,
            effective_timeout: Duration::from_millis(snapshot.timeout_ms),
            effective_wait_for_responder: Duration::from_millis(snapshot.wait_for_responder_ms),
            effective_max_attempts: tightened.max_attempts,
            effective_attempt_timeout: snapshot.attempt_timeout_ms.map(Duration::from_millis),
            attached: matches!(waits_on, WaitsOn::Joined(_)),
            deprecated: op.deprecated,
            prefer: preference_for(&plan, &snapshot),
            selection,
            group_limits,
            plan,
            exchange_pattern: op.exchange_pattern,
            up_window: trail.opening.as_ref().and_then(StreamOpening::up_window),
            up_judge: up_judge_of(
                &op,
                request,
                matches!(waits_on, WaitsOn::Joined(_)),
                snapshot
                    .log_payloads
                    .then(|| call_log_context(&op, &caller, request, call_id, new_call.span_id)),
            ),
            log_trace: log_trace_of(&request.trace, new_call.span_id),
            tenant: caller.tenant.clone(),
            encrypt_payloads: snapshot.encrypt_payloads,
        };
        let admitted = self
            .told_of_the_joined_call(admitted, waits_on, &op, &mut trail.link)
            .await?;
        Ok((caller, admitted))
    }

    /// Replaces what `admitted` says of the call with what the call it joined was admitted under, as its
    /// record stores it, and ends the caller's deadline no later than the call's. A call this node cannot
    /// read, or one whose revision the node cannot read, is never told the current policy in its place: the
    /// first ends the admission, the second is not told the call is deprecated.
    async fn told_of_the_joined_call(
        &self,
        mut admitted: AdmittedCall,
        waits_on: WaitsOn,
        op: &ResolvedOp,
        link: &mut Option<SpanLink>,
    ) -> Result<AdmittedCall, AdmissionError> {
        let WaitsOn::Joined(joined) = waits_on else {
            return Ok(admitted);
        };
        let (values, revision, joined_link) = match self.joined_values(joined).await {
            Ok(read) => read,
            Err(refusal) => return Err(self.duplicate_refused(refusal, op)),
        };
        *link = joined_link;
        admitted.log_trace = joined_link.map(|link| LogTrace {
            trace_id: link.trace_id,
            call_span: link.span_id,
        });
        admitted.deprecated = self.deprecated_under(revision, op).await;
        admitted.revision = values.revision;
        admitted.effective_timeout = values.effective_timeout;
        admitted.effective_wait_for_responder = values.effective_wait_for_responder;
        admitted.effective_max_attempts = values.effective_max_attempts;
        admitted.effective_attempt_timeout = values.effective_attempt_timeout;
        admitted.deadline = values.deadline_of_joiner(admitted.deadline);
        Ok(admitted)
    }

    /// The values the call `joined` was admitted under, and its revision as a number, read from its record.
    async fn joined_values(
        &self,
        joined: CallId,
    ) -> Result<(JoinedValues, RevisionNumber, Option<SpanLink>), AdmissionError> {
        let record = match self.backend.call(&joined).await {
            Ok(Some(record)) => record,
            Ok(None) => return Err(AdmissionError::BackendContradicted { call_id: joined }),
            Err(_unreadable) => return Err(AdmissionError::BackendAmbiguous { call_id: joined }),
        };
        let values = JoinedValues::of_record(&record)
            .ok_or(AdmissionError::BackendContradicted { call_id: joined })?;
        let revision = RevisionNumber::try_from(values.revision)
            .map_err(|_invalid| AdmissionError::BackendContradicted { call_id: joined })?;
        Ok((values, revision, call_link_of(&record)))
    }

    /// Whether `op` is deprecated in `revision`. A revision the node cannot read, by a failed read of the Backend
    /// as by its absence, is not reported deprecated: the flag only warns.
    async fn deprecated_under(&self, revision: RevisionNumber, op: &ResolvedOp) -> bool {
        match self
            .latest
            .admitted_revision(self.backend, op.id.package(), revision)
            .await
        {
            Ok(read) => read
                .and_then(|loaded| loaded.op(&op.id).map(LoadedOp::is_deprecated))
                .unwrap_or(false),
            Err(error) => {
                tracing::warn!(%error, %revision, "the revision of a joined call could not be read; it is not reported deprecated");
                false
            }
        }
    }

    /// What is left of the call's time at Backend time as this node reads it now: the steps before the first
    /// try took some of it.
    fn time_left_until(&self, deadline: Ts) -> Result<Duration, Rejection> {
        let now = self
            .clock
            .backend_now()
            .map_err(|_out_of_range| Rejection::DeadlineUnrepresentable)?;
        let left = deadline.unix_micros().saturating_sub(now.unix_micros());
        Ok(Duration::from_micros(u64::try_from(left).unwrap_or(0)))
    }

    /// The call the caller waits on: its own, or the one that holds its key. A key held by another request, or
    /// by a call whose result the record did not keep, ends the call instead.
    async fn joined(
        &self,
        answer: AdmitAnswer,
        own: CallId,
        op: &ResolvedOp,
    ) -> Result<WaitsOn, AdmissionError> {
        match answer {
            AdmitAnswer::New { .. } => Ok(WaitsOn::Own(own)),
            AdmitAnswer::Attached {
                call_id,
                record_state,
            } => match record_state {
                DedupRecordState::Completed { cached: false } => {
                    Err(self.result_expired(call_id, op).await)
                }
                DedupRecordState::InFlight | DedupRecordState::Completed { cached: true } => {
                    Ok(WaitsOn::Joined(call_id))
                }
            },
            AdmitAnswer::Conflict { call_id } => {
                Err(AdmissionError::IdempotencyConflict { call_id })
            }
        }
    }

    /// How the call that holds the key ended, for the duplicate that finds its result gone.
    async fn result_expired(&self, original: CallId, op: &ResolvedOp) -> AdmissionError {
        let error = self.original_ended(original).await;
        self.duplicate_refused(error, op)
    }

    /// `error`, the refusal of a duplicate. A call the Backend does not confirm leaves the duplicate with the
    /// `INTERNAL` its caller gets and no call of its own to count it when it ends, so it is counted here.
    fn duplicate_refused(&self, error: AdmissionError, op: &ResolvedOp) -> AdmissionError {
        if error.counted_outcome().is_none()
            && let Some(metrics) = &self.metrics
        {
            metrics.call_refused(&op.id, op.exchange_pattern, error.outcome().code());
        }
        error
    }

    async fn original_ended(&self, original: CallId) -> AdmissionError {
        match self.backend.call(&original).await {
            Ok(Some(record)) => match record.outcome {
                Some(outcome) => AdmissionError::ResultExpired {
                    call_id: original,
                    code: outcome.code(),
                    executed: outcome.executed(),
                    attempts: outcome.attempts,
                },
                None => AdmissionError::BackendContradicted { call_id: original },
            },
            Ok(None) => AdmissionError::BackendContradicted { call_id: original },
            Err(_unreadable) => AdmissionError::BackendAmbiguous { call_id: original },
        }
    }

    /// Whether the op's call rule allows the call, compiled once per revision and request type where a cache is given.
    fn authorize(
        &self,
        policy: &EffectiveOpPolicy,
        context: &CallContext<'_>,
    ) -> Result<(), Rejection> {
        authorize_call(
            policy,
            context,
            self.cel,
            self.auth.authz_defaults(),
            &self.call_rules,
        )
    }

    /// How the group of the call is chosen, with the group a TARGETED op pins it to resolved once, here.
    fn selection(
        &self,
        policy: &EffectiveOpPolicy,
        context: &CallContext<'_>,
        tightened: &TightenedPolicy,
    ) -> Result<GroupSelection, Rejection> {
        match policy.group_selection.mode.value {
            group_selection::Mode::Targeted => {
                let computed = resolve_target(policy, context, self.cel, &self.group_targets)?
                    .map(|target| {
                        GroupName::try_from(target.as_str()).map_err(Rejection::TargetNotAGroup)
                    })
                    .transpose()?;
                let target =
                    match_target_group(computed.as_ref(), tightened.target_group.as_ref())?;
                Ok(GroupSelection::Targeted(target))
            }
            group_selection::Mode::Preferred => Ok(GroupSelection::Preferred(
                policy.group_selection.preferred.value.clone(),
            )),
            group_selection::Mode::Any | group_selection::Mode::Unspecified => {
                Ok(GroupSelection::Any)
            }
        }
    }

    /// Envelopes the protected fields of `call`, or refuses the call where the key to do it with cannot be had.
    ///
    /// A key the provider could not give, as against refused to give, is asked for again after the backoff
    /// floor while the wait leaves the admission try floor of the call's time.
    async fn seal_call(
        &self,
        call: &mut NewCall,
        exchange_pattern: ExchangePattern,
        deadline: Ts,
    ) -> Result<(), AdmissionError> {
        loop {
            let failure = match sealing::seal_call(&self.seal, call, exchange_pattern).await {
                Ok(()) => return Ok(()),
                Err(failure) => failure,
            };
            let left = self.time_left_until(deadline)?;
            let retry =
                failure.is_transient() && left.saturating_sub(BACKOFF_FLOOR) >= ADMIT_TRY_FLOOR;
            if !retry {
                tracing::warn!(%failure, call_id = %call.call_id, "a call is refused: its payloads cannot be sealed");
                return Err(AdmissionError::KeyUnavailable);
            }
            let local = self.clock.local();
            if let Some(wake_at) = instant_after(local.now(), BACKOFF_FLOOR) {
                local.sleep_until(wake_at).await;
            }
        }
    }

    /// Asks the Backend to admit `new_call`, again where the policy allows, within the time the call has left.
    async fn admit_with_retries(
        &self,
        op: &ResolvedOp,
        quotas: &[AppliedQuota],
        new_call: &NewCall,
        snapshot: &PolicySnapshot,
        deadline: Ts,
    ) -> Result<AdmitAnswer, AdmissionError> {
        let budget =
            AdmitRetryBudget::new(ADMIT_TRIES).following(AdmissionRetry::of_snapshot(snapshot));
        let left = self.time_left_until(deadline)?;
        let verdict = self.verdict_of_confirmation(left);
        if verdict == Verdict::Refused {
            return Err(self.refused_unconfirmed());
        }
        let slot = if verdict == Verdict::Probe {
            self.pacing
                .as_ref()
                .map(pacing::AdmissionPacing::take_place_ahead)
        } else {
            self.slot_under_the_cap(left).await?
        };
        let left = self.time_left_until(deadline)?;
        if slot.is_some() && verdict == Verdict::Sent {
            if self.verdict_of_confirmation(left) == Verdict::Refused {
                return Err(self.refused_unconfirmed());
            }
            if left.is_zero() {
                self.refused_by_pacing(AdmissionRefusal::DeadlinePassed);
                return Err(AdmissionError::AdmissionDeadlinePassed);
            }
        }
        let _held = slot;
        match admit_through(
            |call| self.admission_try(&op.id, quotas, call),
            self.clock.local(),
            new_call,
            budget,
            left,
            &|end| {
                if let Some(confirmation) = &self.confirmation {
                    confirmation.observed(end);
                }
            },
        )
        .await
        {
            Ok(answer) => Ok(answer),
            Err(failure) => Err(refused_admission(failure, new_call.call_id, quotas)),
        }
    }

    fn verdict_of_confirmation(&self, left: Duration) -> Verdict {
        self.confirmation
            .as_ref()
            .map_or(Verdict::Sent, |confirmation| confirmation.verdict(left))
    }

    fn refused_unconfirmed(&self) -> AdmissionError {
        self.refused_by_pacing(AdmissionRefusal::BackendUnconfirmed);
        AdmissionError::BackendNotConfirming
    }

    /// A place under the admission cap for an admission whose call has `left` of its time: at once where the node
    /// paces nothing, after the admissions queued before it otherwise, or the refusal that ends it before any
    /// Backend command.
    async fn slot_under_the_cap(
        &self,
        left: Duration,
    ) -> Result<Option<pacing::AdmissionSlot>, AdmissionError> {
        let Some(pacing) = &self.pacing else {
            return Ok(None);
        };
        match pacing.enter(self.clock.local(), left).await {
            Ok(slot) => Ok(Some(slot)),
            Err(refusal) => {
                self.refused_by_pacing(refusal.reason());
                Err(match refusal {
                    pacing::PacingRefusal::QueueFull => AdmissionError::AdmissionQueueFull,
                    pacing::PacingRefusal::DeadlinePassed => {
                        AdmissionError::AdmissionDeadlinePassed
                    }
                })
            }
        }
    }

    fn refused_by_pacing(&self, reason: AdmissionRefusal) {
        match reason {
            AdmissionRefusal::QueueFull => {
                if let Some(refusals_not_said) = self.refusals.admission_queue_full() {
                    tracing::warn!(
                        refusals_not_said,
                        "admissions are refused: the node's admission queue is full"
                    );
                }
            }
            AdmissionRefusal::DeadlinePassed => {
                if let Some(refusals_not_said) = self.refusals.admission_deadline_passed() {
                    tracing::warn!(
                        refusals_not_said,
                        "admissions are refused: their deadline passed while they waited"
                    );
                }
            }
            AdmissionRefusal::BackendUnconfirmed => tracing::debug!(
                ?reason,
                "an admission is refused before any Backend command"
            ),
        }
        if let Some(metrics) = &self.metrics {
            metrics.admission_refused(reason);
        }
    }

    /// Envelopes the protected fields of `call` and the first item its header carries, which the opening appends
    /// once the call is admitted: a key that cannot be had refuses the call before it exists.
    async fn seal_new_call(
        &self,
        call: &mut NewCall,
        op: &ResolvedOp,
        opening: Option<&mut StreamOpening>,
        deadline: Ts,
    ) -> Result<(), AdmissionError> {
        self.seal_call(call, op.exchange_pattern, deadline).await?;
        let Some(opening) = opening else {
            return Ok(());
        };
        let place = ChannelPlace {
            call_id: call.call_id,
            op: op.id.clone(),
            tenant: call.record.tenant.clone(),
            encrypt_payloads: call
                .record
                .policy
                .as_ref()
                .is_some_and(|policy| policy.encrypt_payloads),
            deadline,
        };
        opening
            .seal_first_item(&StreamSealer::new(&self.seal, self.clock), &place)
            .await
            .map_err(|failure| {
                tracing::warn!(%failure, call_id = %call.call_id, "a call is refused: its first item cannot be sealed");
                AdmissionError::KeyUnavailable
            })
    }

    /// The call the Backend stores.
    #[expect(
        clippy::too_many_arguments,
        reason = "the call record holds every field the admission decided"
    )]
    fn new_call(
        &self,
        request: &AdmissionRequest,
        op: &ResolvedOp,
        caller: &Caller,
        snapshot: &PolicySnapshot,
        metadata: &CallMetadata,
        scope: String,
        call_id: CallId,
        timeout: Duration,
        selection: &GroupSelection,
        claim: Option<&Claim>,
    ) -> NewCall {
        let forward = ForwardBlob {
            client: Some(Identity {
                id: caller.client.id.clone(),
                attributes: HashMap::new(),
                labels: caller
                    .client
                    .labels
                    .iter()
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect(),
            }),
            user: user_identity(&caller.user),
        };
        let user = UserKey::of(&caller.user);
        let record = CallRecordInit {
            call_id: call_id.to_string(),
            op_id: op.id.to_string(),
            contract: op.revision.meta().package.to_string(),
            revision: op.revision.meta().revision.get(),
            content_hash: op.revision.meta().content_hash.to_string(),
            exchange_pattern: op.exchange_pattern.into(),
            policy: Some(snapshot.clone()),
            tenant: caller.tenant.clone(),
            scope,
            client_id: caller.client.id.clone(),
            user_subject: user.subject.to_owned(),
            user_issuer: user.issuer.to_owned(),
            idempotency_key: claim.map_or_else(String::new, |claim| claim.key.as_str().to_owned()),
            request: carried_request(op.exchange_pattern, request),
            forward: forward.encode_to_vec(),
            metadata: metadata.encode_to_vec(),
            trace: Some(request.trace.clone()),
            caller_node: self.node_id.to_string(),
            stop_grace_ms: self
                .housekeeping
                .stop_grace
                .map_or(0, |grace| milliseconds(grace.as_duration())),
            pinned_group: selection
                .pinned_group()
                .map_or_else(String::new, GroupName::to_string),
            first_item_carried: carries_first_item(op.exchange_pattern, request),
            trace_user_attributes: self
                .spans
                .as_ref()
                .filter(|_| ostrel_backend::types::is_sampled(Some(&request.trace)))
                .and_then(|spans| spans.stored_user_attributes(&caller.user)),
            sealed_trace_user_attributes: Vec::new(),
        };
        NewCall {
            call_id,
            op: op.id.clone(),
            record,
            forwarded_token: forwarded_token(snapshot, request),
            timeout,
            dispatch_grace: self.housekeeping.dispatch_grace.as_duration(),
            dedup: claim.map(|claim| claim.dedup),
            quotas: Vec::new(),
            span_id: self.span_ids.draw(),
        }
    }
}

/// The call a caller waits on.
enum WaitsOn {
    Own(CallId),
    Joined(CallId),
}

impl WaitsOn {
    fn call_id(&self) -> CallId {
        match self {
            Self::Own(call_id) | Self::Joined(call_id) => *call_id,
        }
    }
}

/// The key a call claims and the Dedup Record claim the Backend takes for it.
struct Claim {
    key: IdempotencyKey,
    dedup: DedupSpec,
}

impl Claim {
    /// The claim of a call that has a key; a key cannot be claimed in a scope nobody has.
    fn of(
        key: Option<IdempotencyKey>,
        scope: &str,
        request: &DynamicMessage,
    ) -> Result<Option<Self>, Rejection> {
        let Some(key) = key else {
            return Ok(None);
        };
        if scope.is_empty() {
            return Err(Rejection::IdempotencyScopeAnonymous);
        }
        let dedup = DedupSpec::of(scope, key.as_str(), request_hash(request));
        Ok(Some(Self { key, dedup }))
    }
}

/// A new call id, in the slot of the key the call claims, if it claims one.
fn call_id_for(claim: Option<&Claim>) -> CallId {
    claim.map_or_else(CallId::generate, |claim| {
        CallId::generate_in(claim.dedup.slot())
    })
}

/// The key the call claims, from where its op reads it.
fn call_key(
    op: &ResolvedOp,
    request: &DynamicMessage,
    tightened: &TightenedPolicy,
) -> Result<Option<IdempotencyKey>, Rejection> {
    let Some(source) = &op.policy.idempotency.key_source.value else {
        return Ok(None);
    };
    key_of_call(source, request, tightened.idempotency_key.as_deref())
        .and_then(|key| require_key(op.policy.delivery.value, source, key))
        .map_err(Rejection::IdempotencyKey)
}

/// The request with its payload as protobuf, where the caller wrote it as JSON. The JSON is read by the
/// descriptors of the revision the admission resolved, which is also the revision the call is recorded under, so
/// that the same request hashes the same whichever edge it came by.
fn transcoded_request(
    op: &ResolvedOp,
    request: &AdmissionRequest,
) -> Result<Option<AdmissionRequest>, Rejection> {
    let (PayloadForm::Json, Some(json)) = (request.payload_form, &request.payload) else {
        return Ok(None);
    };
    let protobuf = json_to_protobuf(
        op.request_schema.message(),
        json,
        op.policy.json_unknown_fields.value,
    )
    .map_err(Rejection::JsonPayload)?;
    Ok(Some(AdmissionRequest {
        payload: Some(protobuf),
        payload_form: PayloadForm::Protobuf,
        ..request.clone()
    }))
}

/// The payload of the header as the call's pattern reads it: the request of a call whose caller sends none
/// of the items, and item 1 of what it sends otherwise.
fn checked_payload(
    op: &ResolvedOp,
    request: &AdmissionRequest,
    cel: &CelCompiler,
) -> Result<DynamicMessage, Rejection> {
    match op.exchange_pattern {
        ExchangePattern::StreamRequest | ExchangePattern::Channel => {
            if request.payload.is_none()
                && let Some(read_by) = request_reader(&op.policy, cel)
            {
                return Err(Rejection::FirstItemRequired { read_by });
            }
            validate_first_item(
                &op.request_schema,
                request.type_name.as_deref(),
                request.payload.as_deref(),
                first_item_limit(&op.policy.stream),
                item_checks(&op.policy.stream),
            )
        }
        ExchangePattern::Unspecified
        | ExchangePattern::RequestResponse
        | ExchangePattern::RequestStream => validate_request(
            &op.request_schema,
            request.type_name.as_deref(),
            request.payload.as_deref(),
            op.policy.max_request_bytes.value,
        ),
    }
}

/// The judge of the items a caller sends after admission: none for a call that joined another or has no `up`
/// channel; the first item the header carried is counted already. An op that logs payloads has the judge write
/// the first item it takes, in `log_context`: a header that carried item 1 had it written at admission.
fn up_judge_of(
    op: &ResolvedOp,
    request: &AdmissionRequest,
    attached: bool,
    log_context: Option<CallLogContext>,
) -> Option<ItemJudge> {
    if attached
        || !matches!(
            op.exchange_pattern,
            ExchangePattern::StreamRequest | ExchangePattern::Channel
        )
    {
        return None;
    }
    let stream = &op.policy.stream;
    let judge = ItemJudge::new(
        ItemRules {
            max_item_bytes: stream.max_item_bytes.value.bytes(),
            max_items: stream.max_items.value.filter(|limit| *limit > 0),
            validate: stream.validate_items.value,
            schema: op.request_schema.clone(),
        },
        Sender::Caller,
        u64::from(carries_first_item(op.exchange_pattern, request)),
    );
    Some(match log_context {
        Some(context) => judge.logging_its_first_item(context),
        None => judge,
    })
}

/// The limits of how many attempts each group may run at once, from the policy snapshot.
fn group_limits_of(snapshot: &PolicySnapshot) -> Result<GroupLimits, Rejection> {
    GroupLimits::parse(snapshot.group_max_in_flight.as_ref())
        .map_err(|error| Rejection::AdmissionInvalid(error.to_string()))
}

/// Whether the header of the call carries item 1 of `up`, which only a caller that sends items has.
fn carries_first_item(exchange_pattern: ExchangePattern, request: &AdmissionRequest) -> bool {
    matches!(
        exchange_pattern,
        ExchangePattern::StreamRequest | ExchangePattern::Channel
    ) && request.payload.is_some()
}

/// How the call dispatches, as its policy snapshot says.
fn plan_of(call_id: CallId, snapshot: &PolicySnapshot) -> Result<DispatchPlan, Rejection> {
    DispatchPlan::of_snapshot(call_id, snapshot)
        .map_err(|error| Rejection::AdmissionInvalid(error.to_string()))
}

/// How much of its rules the first item of a call is checked for: what its op says of validating items.
fn item_checks(stream: &EffectiveStream) -> ItemChecks {
    if stream.validate_items.value {
        ItemChecks::Validated
    } else {
        ItemChecks::Decodes
    }
}

/// The request a call's record keeps: the payload of the header where it is the request, and nothing where it
/// is item 1 of a channel, which the call keeps there.
fn carried_request(exchange_pattern: ExchangePattern, request: &AdmissionRequest) -> Vec<u8> {
    if crate::payload_seal::carries_request(exchange_pattern) {
        request.payload.clone().unwrap_or_default()
    } else {
        Vec::new()
    }
}

/// The deadline of a call admitted at `admitted_at` with the effective timeout.
fn deadline(admitted_at: Ts, timeout: Duration) -> Result<Ts, AdmissionError> {
    let deadline = instant_after(admitted_at, timeout).ok_or(Rejection::DeadlineUnrepresentable)?;
    Ok(deadline)
}

/// What a counter labels a call with, of the op its admission resolved.
struct OpLabels {
    op: OpId,
    exchange_pattern: ExchangePattern,
}

impl OpLabels {
    fn of(op: &ResolvedOp) -> Self {
        Self {
            op: op.id.clone(),
            exchange_pattern: op.exchange_pattern,
        }
    }
}

/// What the Backend answered to a call, as a Dedup Record sees it: `new` is counted only for a call that claims a
/// key, as a call without one creates no record; none for it otherwise.
fn dedup_result(answer: AdmitAnswer, claims_key: bool) -> Option<DedupResult> {
    match answer {
        AdmitAnswer::New { .. } => claims_key.then_some(DedupResult::New),
        AdmitAnswer::Attached { record_state, .. } => Some(match record_state {
            DedupRecordState::InFlight => DedupResult::Attached,
            DedupRecordState::Completed { cached: true } => DedupResult::Cached,
            DedupRecordState::Completed { cached: false } => DedupResult::Expired,
        }),
        AdmitAnswer::Conflict { .. } => Some(DedupResult::Conflict),
    }
}

/// How a call whose admission did not succeed ends: the outcome its caller gets. `Ambiguous` and `Contradicted`
/// leave `call_id` in the error, as the call may exist and the caller attaches to it with that id.
fn refused_admission(
    failure: AdmitFailure,
    call_id: CallId,
    quotas: &[AppliedQuota],
) -> AdmissionError {
    match failure {
        AdmitFailure::Unavailable => AdmissionError::Unavailable,
        AdmitFailure::ContractBeingDeleted => AdmissionError::ContractBeingDeleted,
        AdmitFailure::ContractDeleted => Rejection::UnknownOp.into(),
        AdmitFailure::Throttled { quota, retry_after } => {
            let terms = terms_of(quotas, &quota);
            AdmissionError::Throttled {
                quota,
                retry_after,
                terms,
            }
        }
        AdmitFailure::ShareUnenforceable { detail } => Rejection::AdmissionInvalid(detail).into(),
        AdmitFailure::Invalid { detail } => {
            tracing::error!(%call_id, %detail, "the Backend found an admission the node built invalid");
            AdmissionError::BackendRefused
        }
        AdmitFailure::Ambiguous => AdmissionError::BackendAmbiguous { call_id },
        AdmitFailure::Contradicted(_) => AdmissionError::BackendContradicted { call_id },
    }
}

/// The terms of the quota named `name` among the ones the call was admitted under.
fn terms_of(quotas: &[AppliedQuota], name: &str) -> Option<QuotaTerms> {
    quotas
        .iter()
        .find(|quota| quota.name == name)
        .map(|quota| quota.terms)
}

/// What the call opens its streams with, from the header's payload as the first item where the pattern has one.
fn opening_of(
    op: &ResolvedOp,
    stream: &EffectiveStream,
    request: &AdmissionRequest,
) -> Option<StreamOpening> {
    StreamOpening::of(
        op.exchange_pattern,
        stream,
        &request.options,
        request.payload.as_deref(),
    )
}

/// The request of a call this admission created, as an op that logs payloads has it written. The payload of
/// a call whose request is a stream is its first item, which has a line of its own.
fn log_request_payload(
    op: &ResolvedOp,
    caller: &Caller,
    request: &AdmissionRequest,
    decoded: &DynamicMessage,
    call_id: CallId,
    call_span: SpanId,
) {
    let line = if matches!(
        op.exchange_pattern,
        ExchangePattern::StreamRequest | ExchangePattern::Channel
    ) {
        PayloadLine::FirstRequestItem
    } else {
        PayloadLine::Request
    };
    let Some(bytes) = &request.payload else {
        return;
    };
    let context = call_log_context(op, caller, request, call_id, call_span);
    log_payload(&context, line, bytes.len(), || shown(decoded, bytes.len()));
}

/// Where the lines about the payloads of a call this admission created are written: its call, op, caller and the
/// call's trace.
fn call_log_context(
    op: &ResolvedOp,
    caller: &Caller,
    request: &AdmissionRequest,
    call_id: CallId,
    call_span: SpanId,
) -> CallLogContext {
    let context = CallLogContext::of(call_id).op(&op.id).caller(caller);
    match log_trace_of(&request.trace, call_span) {
        Some(trace) => context.in_call_trace(&trace),
        None => context,
    }
}

/// The trace a call is stored in and the call's own span: none where the context the call is stored with is
/// not usable.
fn log_trace_of(stored: &TraceContext, call_span: SpanId) -> Option<LogTrace> {
    Some(LogTrace {
        trace_id: TraceId::from_traceparent(&stored.traceparent).ok()?,
        call_span,
    })
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;

#[cfg(test)]
#[path = "not_confirming_backend_test.rs"]
mod not_confirming_backend_test;

#[cfg(test)]
#[path = "unconfirmed_admissions_test.rs"]
mod unconfirmed_admissions_test;

#[cfg(test)]
#[path = "pacing_admission_test.rs"]
mod pacing_admission_test;

#[cfg(test)]
#[path = "admit_spans_test.rs"]
mod admit_spans_test;

#[cfg(test)]
#[path = "request_payload_log_test.rs"]
mod request_payload_log_test;
