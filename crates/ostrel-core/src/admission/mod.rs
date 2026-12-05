//! The admission of a call: the steps of the call lifecycle that decide whether a call runs, and the
//! policy snapshot the call carries.

pub mod admit_retry;
pub mod caller;
pub mod caller_options;
pub mod custom_metadata;
pub mod idempotency_key;
pub mod op_expressions;
pub mod op_resolution;
pub mod rejection;
pub mod request_hash;
pub mod request_payload;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ostrel_auth::cel::CelCompiler;
use ostrel_backend::Backend;
use ostrel_backend::types::NewCall;
use ostrel_config::{HousekeepingConfig, ListenerConfig, MetadataConfig, QuotaConfig};
use ostrel_proto::identifiers::{CallId, GroupName, NodeId, OpId, Ts};
use ostrel_proto::ostrel::gateway::v1::{Identity, TraceContext};
use ostrel_proto::ostrel::group_selection;
use ostrel_proto::ostrel::internal::v1::{
    CallMetadata, CallRecordInit, ForwardBlob, PolicySnapshot,
};
use ostrel_registry::latest_revisions::LatestRevisions;
use ostrel_registry::op_policy::EffectiveOpPolicy;
use prost::Message as _;
use tokio::time::Instant;

use crate::admission::admit_retry::{ADMIT_TRIES, AdmitFailure, AdmitRetryBudget};
use crate::admission::caller::{Caller, CallerAuth, identify_caller};
use crate::admission::caller_options::{
    CallOptions, TightenedPolicy, match_target_group, milliseconds, tighten_caller_options,
    tightened_policy,
};
use crate::admission::custom_metadata::validate_metadata;
use crate::admission::op_expressions::{
    CallContext, authorize_call, resolve_scope, resolve_target,
};
use crate::admission::op_resolution::{ResolvedOp, check_listener_support, resolve_op};
use crate::admission::rejection::{AdmissionError, Rejection};
use crate::admission::request_payload::validate_request;
use crate::dispatch::{DispatchableCall, Dispatcher, GroupDraw, GroupSelection};
use crate::metrics::Metrics;
use crate::node_clock::{NodeClock, instant_after, system_time};
use crate::policy_snapshot::policy_snapshot;
use crate::supported_semantics::check_supported_semantics;

/// A call as the edge hands it to the core.
#[derive(Clone)]
pub struct AdmissionRequest {
    pub op: String,
    pub listener: ListenerConfig,
    /// The caller's access token.
    pub client_token: Option<String>,
    pub user_token: Option<String>,
    pub payload: Option<Vec<u8>>,
    /// The request message type the caller says it sends.
    pub type_name: Option<String>,
    pub metadata: BTreeMap<String, String>,
    pub options: CallOptions,
    /// The node that admits the call.
    pub node_id: NodeId,
    pub trace: TraceContext,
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
    /// Whether the call joined an existing one by its idempotency key. Always false while admission sends no
    /// Dedup Record, as a Backend answers `Attached` only for a call that carries one; filling it from the
    /// `Admission` waits for deduplication.
    pub attached: bool,
    pub deprecated: bool,
    /// How the group of the call is chosen, with the group a TARGETED op pinned it to.
    pub selection: GroupSelection,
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
    node_id: NodeId,
    metrics: Option<Arc<Metrics>>,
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
            node_id,
            metrics: None,
        }
    }

    /// The pipeline records what it admits in `metrics`: how long each admission took, and which calls
    /// went to a deprecated op.
    #[must_use]
    pub fn measured_by(mut self, metrics: Arc<Metrics>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    /// Admits the call, or ends it with the outcome of the step that refused it.
    pub async fn admit(&self, request: AdmissionRequest) -> Result<AdmittedCall, AdmissionError> {
        let started = Instant::now();
        let admitted = self.admit_call(request).await?;
        if let Some(metrics) = &self.metrics {
            metrics.admission_observed(&admitted.op, started.elapsed());
            if admitted.deprecated {
                metrics.deprecated_call_admitted(&admitted.op);
            }
        }
        self.dispatch(&admitted).await;
        Ok(admitted)
    }

    /// Dispatches the call the Backend admitted, as the reaper of its `Dispatch` watchdog does for a call whose
    /// node did not. A dispatch that fails leaves the call admitted and its watchdog entry in place, so the
    /// caller is still accepted and a reaper on any node finishes the dispatch.
    async fn dispatch(&self, admitted: &AdmittedCall) {
        let dispatcher = Dispatcher::new(
            self.backend,
            self.clock,
            &self.housekeeping,
            GroupDraw::UNIFORM,
        );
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

    async fn admit_call(&self, request: AdmissionRequest) -> Result<AdmittedCall, AdmissionError> {
        let admitted_at = self
            .clock
            .backend_now()
            .map_err(|_out_of_range| Rejection::DeadlineUnrepresentable)?;
        let now = system_time(self.clock.local_now());
        let caller = identify_caller(
            &request.listener,
            request.client_token.as_deref(),
            request.user_token.as_deref(),
            &self.auth,
            now,
        )?;
        let op = resolve_op(self.latest, &request.op, &request.listener)?;
        check_listener_support(&op, &request.listener)?;
        check_supported_semantics(
            &op.id,
            &op.policy,
            op.exchange_pattern,
            &self.cluster_quotas,
        )
        .map_err(Rejection::from)?;
        let payload = validate_request(
            &op.request_schema,
            request.type_name.as_deref(),
            request.payload.as_deref(),
            op.policy.max_request_bytes.value,
        )?;
        let metadata =
            validate_metadata(&request.metadata, &self.metadata).map_err(Rejection::from)?;
        let context = CallContext {
            op: &op.id,
            caller: &caller,
            request: &payload,
            now,
        };
        authorize_call(&op.policy, &context, self.cel, self.auth.authz_defaults())?;
        let tightened = tighten_caller_options(&op.policy, &request.options)?;
        let policy = tightened_policy(&op.policy, &tightened);
        let snapshot = policy_snapshot(&policy, op.exchange_pattern)
            .map_err(Rejection::PolicyUnrepresentable)?;
        let deadline = deadline(admitted_at, tightened.timeout)?;
        let scope = resolve_scope(&policy, &caller, &op.id, self.cel)?;
        let selection = self.selection(&policy, &context, &tightened)?;
        let call_id = CallId::generate();
        let new_call = self.new_call(
            &request, &op, &caller, &tightened, &snapshot, &metadata, scope, call_id, deadline,
            &selection,
        );
        let budget = AdmitRetryBudget::new(ADMIT_TRIES, tightened.timeout);
        match admit_retry::admit_with_retries(self.backend, &new_call, budget, tightened.timeout)
            .await
        {
            Ok(()) => Ok(AdmittedCall {
                call_id,
                op: op.id.clone(),
                revision: op.revision.meta().revision.get(),
                admitted_at,
                deadline,
                effective_timeout: tightened.timeout,
                effective_wait_for_responder: tightened.wait_for_responder,
                effective_max_attempts: tightened.max_attempts,
                attached: false,
                deprecated: op.deprecated,
                selection,
            }),
            Err(AdmitFailure::Unavailable) => Err(AdmissionError::Unavailable),
            Err(AdmitFailure::Ambiguous) => Err(AdmissionError::BackendAmbiguous { call_id }),
            Err(AdmitFailure::Contradicted(_)) => {
                Err(AdmissionError::BackendContradicted { call_id })
            }
        }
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
                let computed = resolve_target(policy, context, self.cel)?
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
        tightened: &TightenedPolicy,
        snapshot: &PolicySnapshot,
        metadata: &CallMetadata,
        scope: String,
        call_id: CallId,
        deadline: Ts,
        selection: &GroupSelection,
    ) -> NewCall {
        let forward = ForwardBlob {
            client: Some(Identity {
                id: caller.client.id.clone(),
                attributes: None,
                labels: caller
                    .client
                    .labels
                    .iter()
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect(),
            }),
            user: None,
            token: Vec::new(),
        };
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
            user_subject: String::new(),
            user_issuer: String::new(),
            idempotency_key: tightened.idempotency_key.clone().unwrap_or_default(),
            request: request.payload.clone().unwrap_or_default(),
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
        };
        NewCall {
            call_id,
            op: op.id.clone(),
            record,
            deadline,
            dispatch_grace: self.housekeeping.dispatch_grace.as_duration(),
            dedup: None,
            quotas: Vec::new(),
        }
    }
}

/// The deadline of a call admitted at `admitted_at` with the effective timeout.
fn deadline(admitted_at: Ts, timeout: Duration) -> Result<Ts, AdmissionError> {
    let deadline = instant_after(admitted_at, timeout).ok_or(Rejection::DeadlineUnrepresentable)?;
    Ok(deadline)
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
