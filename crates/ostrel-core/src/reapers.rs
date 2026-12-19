//! The reapers of one node: the loops that claim due expiry entries and make the transition each calls for.

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ostrel_backend::types::{ClaimId, Expired, ExpiryKind, ExpirySubject};
use ostrel_backend::{Backend, BackendError};
use ostrel_config::HousekeepingConfig;
use ostrel_gateway_proto::identifiers::NodeId;
use tracing::{Instrument as _, Span};

use crate::armed_waits::{announced, reaper_label};
use crate::attempt_lease::{AttemptLeaseEnded, lease_lost};
use crate::attempt_timeout::{TimedOutAttempt, stop_timed_out_attempt};
use crate::call_deadline::{DeadlineReached, deadline_due};
use crate::call_log::CallLogContext;
use crate::dispatch::{
    DispatchError, Dispatched, Dispatcher, QueueExpiry, QueueExpiryError, expire_unclaimed,
};
use crate::jitter::{IntervalJitter, wait_a_jittered};
use crate::metrics::Metrics;
use crate::node_lease::node_lost;
use crate::progress_timeout::{SilentAttempt, stop_silent_attempt};
use crate::stop_grace::{StopGraceEnded, give_up_stopping};
use crate::stream_end::{StreamEnded, stream_idle_due};

/// How long a claimed entry stays hidden from every other reaper while the node that claimed it handles it.
/// It bounds how long an entry waits when the node handling it dies, so it is kept well above the time any
/// handler needs and well below the shortest call deadline an operator would set.
///
/// A pass handles its entries one after another, so it stops starting new ones once half of the hold has passed
/// since its claim, by the node's monotonic clock: the entry in hand finishes well inside the hold, and the
/// rest come due again for the next pass of any node rather than being handled by two at once.
pub const CLAIM_TTL: Duration = Duration::from_secs(30);

/// How long after its claim a pass still starts handling an entry.
pub const HANDLING_WINDOW: Duration = Duration::from_secs(CLAIM_TTL.as_secs() / 2);

/// What a reaper's handler made of one due entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handled {
    Dispatched(Dispatched),
    QueueExpired(QueueExpiry),
    DeadlineReached(DeadlineReached),
    StopGraceEnded(StopGraceEnded),
    AttemptLeaseEnded(AttemptLeaseEnded),
    AttemptTimedOut(TimedOutAttempt),
    SilentAttemptStopped(SilentAttempt),
    StreamEnded(StreamEnded),
    /// The lease of a node that stopped heartbeating was given up, and the streams it held were interrupted.
    NodeLost,
}

/// Why a due entry was not handled. The entry stays claimed in every case, so it comes due again after the
/// claim ttl and another reaper tries it.
#[derive(Debug, thiserror::Error)]
pub enum ReaperError {
    /// An entry of a kind the core loop never creates, or one whose subject its handler cannot act on.
    #[error("{kind} entries are not part of the core loop")]
    OutsideTheCoreLoop { kind: ExpiryKind },
    #[error(transparent)]
    Dispatch(#[from] DispatchError),
    #[error(transparent)]
    QueueExpiry(#[from] QueueExpiryError),
    #[error(transparent)]
    Backend(#[from] BackendError),
}

/// What one pass of one reaper did. Every entry it claimed was handled, except the `failed` ones and the
/// `deferred` ones, which the claim hold brings back for another pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReaperPass {
    pub kind: ExpiryKind,
    pub claimed: usize,
    pub deferred: usize,
    pub failed: usize,
}

/// The reapers of one node: one loop per expiry kind, each claiming a batch of due entries every reaper
/// interval and driving each of them to the handler that owns its rule.
pub struct Reapers<'a> {
    backend: &'a dyn Backend,
    dispatcher: Dispatcher<'a>,
    batch: u32,
    interval: Duration,
    jitter: IntervalJitter<'a>,
    metrics: Option<Arc<Metrics>>,
    /// Names this node's claims among those of every node, with a count of its own.
    claimer: NodeId,
    claims_made: AtomicU64,
    held: Mutex<BTreeMap<ExpiryKind, HeldClaim>>,
}

/// The claim of a kind that a reaper still has something to do with.
#[derive(Debug, Clone)]
struct HeldClaim {
    id: ClaimId,
    /// Whether the Backend may have applied the claim although its answer never arrived, so that the next pass
    /// repeats it; otherwise the claim answered and some of its entries were left unhandled.
    unanswered: bool,
    /// When the claim was first sent, by the node's monotonic clock: the Backend's hold on its entries cannot
    /// have begun before, so handling that starts within `HANDLING_WINDOW` of it ends inside the hold, whether
    /// the claim was answered at once or repeated after a lost answer.
    sent_at: Duration,
}

impl<'a> Reapers<'a> {
    /// The expiry kinds the core loop's calls create; a node runs one reaper for each of them.
    pub const KINDS: [ExpiryKind; 11] = [
        ExpiryKind::NodeLease,
        ExpiryKind::Dispatch,
        ExpiryKind::Wait,
        ExpiryKind::AttemptLease,
        ExpiryKind::AttemptTimeout,
        ExpiryKind::Progress,
        ExpiryKind::StopGrace,
        ExpiryKind::Queue,
        ExpiryKind::CallDeadline,
        ExpiryKind::RetryDue,
        ExpiryKind::StreamIdle,
    ];

    pub fn new(
        backend: &'a dyn Backend,
        dispatcher: Dispatcher<'a>,
        housekeeping: &HousekeepingConfig,
        jitter: IntervalJitter<'a>,
    ) -> Self {
        Self {
            backend,
            dispatcher,
            batch: housekeeping.reaper_batch,
            interval: housekeeping.reaper_interval.as_duration(),
            jitter,
            metrics: None,
            claimer: NodeId::generate(),
            claims_made: AtomicU64::new(0),
            held: Mutex::new(BTreeMap::new()),
        }
    }

    /// Counts every pass in `metrics` once it is over.
    #[must_use]
    pub fn measured_by(mut self, metrics: Arc<Metrics>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    /// Runs a pass of `kind` every jittered reaper interval until `stop` resolves.
    ///
    /// The first wait comes before the first pass, so that the reapers of a cluster whose nodes started
    /// together spread out before they first claim. Stopping releases the claim the reaper still holds: the one
    /// whose answer it never read, and the one whose entries a pass left unhandled, so that they are due for
    /// another node at once; where the release itself fails the claim ttl brings them back, as the death of a
    /// node does.
    pub async fn run_until(&self, kind: ExpiryKind, stop: impl Future<Output = ()>) {
        let mut stop = std::pin::pin!(stop);
        let label = reaper_label(kind);
        loop {
            tokio::select! {
                () = &mut stop => {
                    self.release_held(kind).await;
                    return;
                }
                () = announced(&label, wait_a_jittered(self.dispatcher.local_clock(), self.interval, &self.jitter)) => {}
            }
            match self.pass(kind).await {
                Ok(pass) => tracing::debug!(?pass, "a reaper handled what was due"),
                Err(error) => tracing::warn!(%error, %kind, "a reaper could not claim what is due"),
            }
        }
    }

    /// Claims a batch of due entries of `kind` and drives each to its handler.
    ///
    /// An entry whose handler fails is counted and left where it is, so that one entry can never keep the
    /// rest of a batch from being handled; it comes due again after the claim ttl. Only a claim that fails
    /// ends the pass, because there is nothing to handle then.
    ///
    /// A claim whose answer was lost is repeated by the next pass of its kind under the same id, which returns
    /// the entries it took without the claim ttl passing. A repeat never extends the hold, so a repeat whose
    /// answer is lost again is released by its id and not repeated further, and a repeat whose entries cannot
    /// all be started within the handling window of the first send is released as well: either way the next
    /// pass claims under a new id.
    pub async fn pass(&self, kind: ExpiryKind) -> Result<ReaperPass, BackendError> {
        let unanswered = self.unanswered_claim(kind);
        let repeating = unanswered.is_some();
        let (claim_id, sent_at) = match unanswered {
            Some(held) => (held.id, held.sent_at),
            None => (self.new_claim_id(kind), self.monotonic_now()),
        };
        let due = match self
            .backend
            .claim_expired(claim_id.clone(), kind, self.batch, CLAIM_TTL)
            .await
        {
            Ok(due) => due,
            Err(error) => {
                if matches!(error, BackendError::Ambiguous { .. }) {
                    if repeating {
                        self.forget(kind);
                        self.release_claim(kind, &claim_id).await;
                    } else {
                        self.hold(
                            kind,
                            HeldClaim {
                                id: claim_id,
                                unanswered: true,
                                sent_at,
                            },
                        );
                    }
                }
                return Err(error);
            }
        };
        let mut failed = 0;
        let mut deferred = Vec::new();
        for entry in &due {
            if self.monotonic_now().saturating_sub(sent_at) >= HANDLING_WINDOW {
                deferred.push(entry);
                continue;
            }
            let not_handled = async {
                if let Err(error) = self.handle(&claim_id, entry).await {
                    tracing::warn!(%error, ?entry, "a due entry was not handled; it comes due again");
                    return true;
                }
                false
            }
            .instrument(call_span(entry.subject()))
            .await;
            failed += usize::from(not_handled);
        }
        let unhandled = failed + deferred.len();
        if repeating && !deferred.is_empty() {
            self.forget(kind);
            self.release_claim(kind, &claim_id).await;
        } else if unhandled > 0 {
            self.hold(
                kind,
                HeldClaim {
                    id: claim_id,
                    unanswered: false,
                    sent_at,
                },
            );
        } else if repeating || !due.is_empty() {
            self.forget(kind);
        }
        if deferred.is_empty() {
            if let Some(metrics) = &self.metrics {
                metrics.reaper_pass_over(kind);
            }
        } else {
            tracing::warn!(
                %kind,
                ?deferred,
                "a pass left claimed entries unhandled for want of time; they come due again after the claim ttl"
            );
        }
        Ok(ReaperPass {
            kind,
            claimed: due.len(),
            deferred: deferred.len(),
            failed,
        })
    }

    fn monotonic_now(&self) -> Duration {
        self.dispatcher.local_clock().monotonic_now()
    }

    fn new_claim_id(&self, kind: ExpiryKind) -> ClaimId {
        let count = self.claims_made.fetch_add(1, Ordering::Relaxed);
        #[expect(
            clippy::expect_used,
            reason = "the text starts with a node id, so it is never empty"
        )]
        ClaimId::try_from(format!("{}/{kind}/{count}", self.claimer))
            .expect("a claim id is never empty")
    }

    fn held(&self) -> std::sync::MutexGuard<'_, BTreeMap<ExpiryKind, HeldClaim>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn unanswered_claim(&self, kind: ExpiryKind) -> Option<HeldClaim> {
        self.held()
            .get(&kind)
            .filter(|held| held.unanswered)
            .cloned()
    }

    fn hold(&self, kind: ExpiryKind, claim: HeldClaim) {
        self.held().insert(kind, claim);
    }

    fn forget(&self, kind: ExpiryKind) {
        self.held().remove(&kind);
    }

    async fn release_held(&self, kind: ExpiryKind) {
        let Some(held) = self.held().remove(&kind) else {
            return;
        };
        self.release_claim(kind, &held.id).await;
    }

    async fn release_claim(&self, kind: ExpiryKind, claim_id: &ClaimId) {
        if let Err(error) = self.backend.release_expired(kind, claim_id).await {
            tracing::warn!(%error, %kind, "a reaper could not release its claim; the claim ttl brings the entries back");
        }
    }

    /// Makes the transition the due entry calls for. The handler of each kind owns that kind's rule; what is
    /// shared is that every transition is stale-checked by the Backend, and that an entry whose subject needs
    /// no transition any more is acknowledged rather than left to come due again.
    pub async fn handle(
        &self,
        claim_id: &ClaimId,
        entry: &Expired,
    ) -> Result<Handled, ReaperError> {
        let id = entry.id();
        Ok(match (entry.kind(), entry.subject()) {
            (ExpiryKind::NodeLease, ExpirySubject::Node(node_id)) => {
                node_lost(self.backend, id, claim_id, *node_id).await?;
                Handled::NodeLost
            }
            (ExpiryKind::Dispatch, ExpirySubject::Call(call_id)) => {
                Handled::Dispatched(self.dispatcher.dispatch_due(id, claim_id, *call_id).await?)
            }
            (ExpiryKind::Wait, ExpirySubject::Call(call_id)) => {
                Handled::Dispatched(self.dispatcher.wait_due(id, claim_id, *call_id).await?)
            }
            (ExpiryKind::RetryDue, ExpirySubject::Branch { call_id, branch }) => {
                Handled::Dispatched(
                    self.dispatcher
                        .retry_due(id, claim_id, *call_id, branch)
                        .await?,
                )
            }
            (ExpiryKind::CallDeadline, ExpirySubject::Call(call_id)) => {
                Handled::DeadlineReached(deadline_due(self.backend, id, claim_id, *call_id).await?)
            }
            (ExpiryKind::Queue, ExpirySubject::Attempt(attempt)) => Handled::QueueExpired(
                expire_unclaimed(
                    self.backend,
                    id,
                    claim_id,
                    attempt,
                    &self.dispatcher.backoff(),
                    &self.dispatcher.reselection(),
                    self.dispatcher.retries(),
                )
                .await?,
            ),
            (ExpiryKind::AttemptLease, ExpirySubject::Attempt(attempt)) => {
                Handled::AttemptLeaseEnded(
                    lease_lost(
                        self.backend,
                        id,
                        claim_id,
                        attempt,
                        &self.dispatcher.backoff(),
                        &self.dispatcher.span_ids(),
                        self.dispatcher.retries(),
                    )
                    .await?,
                )
            }
            (ExpiryKind::AttemptTimeout, ExpirySubject::Attempt(attempt)) => {
                Handled::AttemptTimedOut(
                    stop_timed_out_attempt(
                        self.backend,
                        id,
                        claim_id,
                        attempt,
                        &self.dispatcher.backoff(),
                    )
                    .await?,
                )
            }
            (ExpiryKind::Progress, ExpirySubject::Attempt(attempt)) => {
                Handled::SilentAttemptStopped(
                    stop_silent_attempt(
                        self.backend,
                        id,
                        claim_id,
                        attempt,
                        &self.dispatcher.backoff(),
                    )
                    .await?,
                )
            }
            (ExpiryKind::StopGrace, ExpirySubject::Attempt(attempt)) => Handled::StopGraceEnded(
                give_up_stopping(self.backend, id, claim_id, attempt).await?,
            ),
            (ExpiryKind::StreamIdle, ExpirySubject::Call(call_id)) => {
                Handled::StreamEnded(stream_idle_due(self.backend, id, claim_id, *call_id).await?)
            }
            (kind, _) => return Err(ReaperError::OutsideTheCoreLoop { kind }),
        })
    }
}

/// The span of the call a due entry is about, which the lines logged while the entry is handled are in.
fn call_span(subject: &ExpirySubject) -> Span {
    match subject {
        ExpirySubject::Node(_) => Span::none(),
        ExpirySubject::Call(call_id) | ExpirySubject::Branch { call_id, .. } => {
            CallLogContext::of(*call_id).span()
        }
        ExpirySubject::Attempt(attempt) => CallLogContext::of(attempt.call_id)
            .attempt(attempt.attempt)
            .span(),
    }
}

#[cfg(test)]
#[path = "reapers_test.rs"]
mod reapers_test;
