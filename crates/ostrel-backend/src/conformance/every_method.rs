use super::samples::attempt_span_id;
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::time::Duration;

use bytes::Bytes;
use ostrel_gateway_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, ContractPackage, GroupName, OpId, RegId,
};
use ostrel_proto::ostrel::internal::v1::CallRecordInit;
use ostrel_values::{DekId, NodeId, Ts};

use super::samples::span_id;
use crate::types::{
    AttemptProgress, AttemptResult, AuditEvent, AuditFilter, CallFilter, CallSelector,
    CancelRequest, Channel, ClaimId, ClaimRequest, CollectRule, DispatchSpec, Event, ExpiryId,
    ExpiryKind, LocalClaim, NewCall, Next, NodeInfo, Page, RegFilter, RegRenewal, Registration,
    Resolve, ResolveReason, ResolveTarget, RevisionNumber, RevisionWrite, Seq, SessionId,
    StreamDirection, StreamItem, StreamRef, SweepKind, Target, WrappedDek,
};
use crate::{Backend, BackendError};

/// The result of one Backend method that [`call_every_method`] called, without its value.
#[derive(Debug)]
pub struct MethodCall {
    pub method: &'static str,
    pub result: Result<(), BackendError>,
}

/// Calls every async Backend method once, in declaration order, with fixed sample arguments.
///
/// For tests that hold for every method alike, such as an adapter failing every method it does not implement
/// yet, or a decorator forwarding every method.
pub async fn call_every_method(backend: &dyn Backend) -> Vec<MethodCall> {
    let samples = Samples::new();
    let mut called = call_meta_and_contract_methods(backend, &samples).await;
    called.extend(call_node_and_membership_methods(backend, &samples).await);
    called.extend(call_call_methods(backend, &samples).await);
    called.extend(call_stream_methods(backend, &samples).await);
    called.extend(call_expiry_and_notification_methods(backend, &samples).await);
    called.extend(call_crypto_and_audit_methods(backend, &samples).await);
    called
}

async fn call_meta_and_contract_methods(backend: &dyn Backend, s: &Samples) -> Vec<MethodCall> {
    vec![
        outcome("now", backend.now().await),
        outcome("layout_version", backend.layout_version().await),
        outcome("migrate", backend.migrate(1).await),
        outcome(
            "put_revision",
            backend.put_revision(s.revision_write(), Seq::ZERO).await,
        ),
        outcome(
            "delete_contract",
            backend
                .delete_contract(&s.package, Seq::ZERO, &BTreeSet::new())
                .await,
        ),
        outcome("contracts", backend.contracts(Seq::ZERO).await),
        outcome(
            "revision",
            backend.revision(&s.package, RevisionNumber::FIRST).await,
        ),
        outcome("revisions", backend.revisions(&s.package).await),
    ]
}

async fn call_node_and_membership_methods(backend: &dyn Backend, s: &Samples) -> Vec<MethodCall> {
    vec![
        outcome(
            "node_heartbeat",
            backend.node_heartbeat(&s.node(), s.ttl).await,
        ),
        outcome("node_leave", backend.node_leave(&s.node_id).await),
        outcome("nodes", backend.nodes().await),
        outcome(
            "acquire_sampler",
            backend.acquire_sampler(&s.node_id, s.ttl).await,
        ),
        outcome("release_sampler", backend.release_sampler(&s.node_id).await),
        outcome("cluster_counts", backend.cluster_counts().await),
        outcome("register", backend.register(s.registration()).await),
        outcome("renew", backend.renew(&s.session_id, &[s.renewal()]).await),
        outcome("deregister", backend.deregister(&s.reg_id).await),
        outcome("members", backend.members(&s.op, &s.node_id).await),
        outcome(
            "registrations",
            backend
                .registrations(RegFilter::default(), first_page())
                .await,
        ),
    ]
}

async fn call_call_methods(backend: &dyn Backend, s: &Samples) -> Vec<MethodCall> {
    vec![
        outcome("admit", backend.admit(s.new_call()).await),
        outcome("wait", backend.wait_one(&s.call_id, s.at, None).await),
        outcome(
            "dispatch",
            backend.dispatch(&s.call_id, s.dispatch_spec()).await,
        ),
        outcome(
            "dispatch_and_claim",
            backend
                .dispatch_and_claim(&s.call_id, s.dispatch_spec(), s.local_claim())
                .await,
        ),
        outcome(
            "claim_invocations",
            backend.claim_invocations(s.claim_request()).await,
        ),
        outcome(
            "complete",
            backend
                .complete(&s.attempt_ref, AttemptResult::Cancelled, Next::Final)
                .await,
        ),
        outcome("resolve", backend.resolve(s.resolve()).await),
        outcome("progress", backend.progress(&[s.attempt_progress()]).await),
        outcome(
            "cancel",
            backend
                .cancel(CallSelector::CallId(s.call_id), cancel_request())
                .await,
        ),
        outcome("call", backend.call(&s.call_id).await),
        outcome("call_status", backend.call_status(&s.call_id).await),
        outcome(
            "calls",
            backend.calls(CallFilter::default(), first_page()).await,
        ),
        outcome("result", backend.result(&s.call_id).await),
        outcome(
            "branch_results",
            backend.branch_results(&s.call_id, &BTreeSet::new()).await,
        ),
        outcome(
            "dedup_record",
            backend.dedup_record(&s.op, "scope", "key").await,
        ),
    ]
}

async fn call_stream_methods(backend: &dyn Backend, s: &Samples) -> Vec<MethodCall> {
    let stream = s.stream_ref();
    vec![
        outcome("grant", backend.grant(&stream, 1, 1).await),
        outcome("stream_state", backend.stream_state(&stream).await),
        outcome(
            "append",
            backend.append(&stream, StreamItem::End { seq: 1 }).await,
        ),
        outcome("read", backend.read(&stream, 1, 1).await),
        outcome(
            "streaming_calls_of",
            backend.streaming_calls_of(&s.node_id).await,
        ),
    ]
}

async fn call_expiry_and_notification_methods(
    backend: &dyn Backend,
    s: &Samples,
) -> Vec<MethodCall> {
    let ids = std::slice::from_ref(&s.expiry_id);
    vec![
        outcome(
            "claim_expired",
            backend
                .claim_expired(
                    parse::<ClaimId>("claim-1"),
                    ExpiryKind::CallDeadline,
                    1,
                    s.ttl,
                )
                .await,
        ),
        outcome(
            "release_expired",
            backend
                .release_expired(ExpiryKind::CallDeadline, &parse::<ClaimId>("claim-1"))
                .await,
        ),
        outcome(
            "ack_expired",
            backend
                .ack_expired(ExpiryKind::CallDeadline, &parse::<ClaimId>("claim-1"), ids)
                .await,
        ),
        outcome("sweep", backend.sweep(SweepKind::Calls, 1).await),
        outcome("subscribe", backend.subscribe(&[Channel::Contracts]).await),
        outcome(
            "unsubscribe",
            backend.unsubscribe(&[Channel::Contracts]).await,
        ),
        outcome(
            "notify",
            backend
                .notify(
                    Channel::Contracts,
                    Event::ContractsChanged { seq: Seq::ZERO },
                )
                .await,
        ),
    ]
}

async fn call_crypto_and_audit_methods(backend: &dyn Backend, s: &Samples) -> Vec<MethodCall> {
    vec![
        outcome("put_dek", backend.put_dek(WrappedDek::default()).await),
        outcome("dek", backend.dek(&s.dek_id).await),
        outcome(
            "append_audit",
            backend.append_audit(AuditEvent::default()).await,
        ),
        outcome(
            "audit",
            backend.audit(AuditFilter::default(), first_page()).await,
        ),
    ]
}

fn outcome<T>(method: &'static str, result: Result<T, BackendError>) -> MethodCall {
    MethodCall {
        method,
        result: result.map(|_value| ()),
    }
}

const SAMPLE_CONTENT_HASH: &str =
    "sha256:0000000000000000000000000000000000000000000000000000000000000000";

struct Samples {
    package: ContractPackage,
    op: OpId,
    group: GroupName,
    node_id: NodeId,
    reg_id: RegId,
    session_id: SessionId,
    call_id: CallId,
    attempt_ref: AttemptRef,
    dek_id: DekId,
    expiry_id: ExpiryId,
    at: Ts,
    ttl: Duration,
}

impl Samples {
    fn new() -> Self {
        let call_id = CallId::generate();
        Self {
            package: parse("acme.orders.v1"),
            op: parse("acme.orders.v1.Orders/Create"),
            group: parse("default"),
            node_id: NodeId::generate(),
            reg_id: RegId::generate(),
            session_id: parse("session-1"),
            attempt_ref: AttemptRef {
                call_id,
                branch: Branch::Unicast,
                attempt: AttemptNumber::FIRST,
            },
            call_id,
            dek_id: DekId::generate(),
            expiry_id: parse("expiry-1"),
            at: Ts::UNIX_EPOCH,
            ttl: Duration::from_secs(30),
        }
    }

    fn revision_write(&self) -> RevisionWrite {
        RevisionWrite {
            package: self.package.clone(),
            content_hash: parse(SAMPLE_CONTENT_HASH),
            descriptor_set: Bytes::new(),
            pushed_by: "conformance".to_owned(),
            forced: false,
            change_summary: String::new(),
        }
    }

    fn node(&self) -> NodeInfo {
        NodeInfo {
            node_id: self.node_id,
            version: "0.0.0".to_owned(),
            started_at: self.at,
            counts: None,
            lease_ends_at: None,
        }
    }

    fn registration(&self) -> Registration {
        Registration {
            reg_id: self.reg_id,
            client_id: "client-a".to_owned(),
            session_id: self.session_id.clone(),
            node_id: self.node_id,
            group: self.group.clone(),
            ops: vec![self.op.clone()],
            capacity: 1,
            labels: BTreeMap::new(),
            lease_ttl: self.ttl,
            sdk: None,
        }
    }

    fn renewal(&self) -> RegRenewal {
        RegRenewal {
            reg_id: self.reg_id,
            advertised_credits: 1,
        }
    }

    fn new_call(&self) -> NewCall {
        NewCall {
            call_id: self.call_id,
            op: self.op.clone(),
            record: CallRecordInit::default(),
            forwarded_token: None,
            timeout: Duration::ZERO,
            dispatch_grace: self.ttl,
            dedup: None,
            quotas: Vec::new(),
            span_id: span_id("every method"),
        }
    }

    fn dispatch_spec(&self) -> DispatchSpec {
        DispatchSpec {
            prefer: None,
            target: Target::Group {
                span_id: attempt_span_id(),
                branch: Branch::Unicast,
                group: self.group.clone(),
            },
            attempt: AttemptNumber::FIRST,
            queue_expires_at: self.at,
            avoid_session: None,
            collect: Some(CollectRule::All),
        }
    }

    fn claim_request(&self) -> ClaimRequest {
        ClaimRequest {
            claim_id: parse::<ClaimId>("claim-1"),
            reg_id: self.reg_id,
            session_id: self.session_id.clone(),
            node_id: self.node_id,
            max: 1,
            lease_ttl: self.ttl,
            continuation: None,
        }
    }

    fn local_claim(&self) -> LocalClaim {
        LocalClaim {
            claim_id: parse::<ClaimId>("claim-1"),
            reg_id: self.reg_id,
            session_id: self.session_id.clone(),
            node_id: self.node_id,
            lease_ttl: self.ttl,
        }
    }

    fn resolve(&self) -> Resolve {
        Resolve {
            reason: ResolveReason::Deadline,
            target: ResolveTarget::Call(self.call_id),
            next: Next::Final,
        }
    }

    fn attempt_progress(&self) -> AttemptProgress {
        AttemptProgress {
            attempt_ref: self.attempt_ref.clone(),
            session_id: self.session_id.clone(),
            node_id: self.node_id,
            lease_ttl: self.ttl,
            progress: None,
        }
    }

    fn stream_ref(&self) -> StreamRef {
        StreamRef {
            call_id: self.call_id,
            direction: StreamDirection::Up,
        }
    }
}

fn first_page() -> Page {
    Page {
        after: None,
        limit: NonZeroU32::MIN,
    }
}

fn cancel_request() -> CancelRequest {
    CancelRequest {
        reason: "conformance".to_owned(),
        by: "conformance".to_owned(),
    }
}

#[expect(
    clippy::expect_used,
    reason = "every sample literal is a valid identifier, so parsing cannot fail"
)]
fn parse<'a, T>(text: &'a str) -> T
where
    T: TryFrom<&'a str>,
    T::Error: std::fmt::Debug,
{
    T::try_from(text).expect("a sample literal is a valid identifier")
}

#[cfg(test)]
#[path = "every_method_test.rs"]
mod every_method_test;
