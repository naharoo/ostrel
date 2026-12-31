use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use tokio::sync::{Notify, watch};

use ostrel_values::Ts;

use crate::types::{ExpiryId, ExpiryKind, SweepKind};

/// The faults a [`FaultyBackend`](super::FaultyBackend) injects into the calls passing through it. Each count
/// set here replaces the remaining one; `capabilities` is never affected.
#[derive(Debug, Default)]
pub struct Faults {
    plan: Mutex<FaultPlan>,
    clock_still: tokio::sync::Mutex<()>,
    follows_stamped_times: AtomicBool,
}

#[derive(Debug, Default)]
struct FaultPlan {
    unavailable_calls: u32,
    duplicated_calls: u32,
    unfinished_looks: u32,
    dropped_claims: u32,
    notifications: NotificationDelivery,
    hold: Option<Arc<Hold>>,
    subscription_hold: Option<Arc<Hold>>,
    audit_hold: Option<Arc<Hold>>,
    record_read_hold: Option<Arc<Hold>>,
    admission_hold: Option<Arc<Hold>>,
    contract_deletion_hold: Option<Arc<Hold>>,
    group_count_hold: Option<Arc<Hold>>,
    limited_step_hold: Option<Arc<Hold>>,
    failed_admissions: u32,
    lost_step_answers: u32,
    lost_limited_step_answers: u32,
    pass_holds: BTreeMap<PassOf, Arc<Hold>>,
    pass_blocks: BTreeMap<PassOf, Arc<Block>>,
    pass_panics: BTreeMap<PassOf, u32>,
    claim_panics: BTreeMap<ExpiryKind, u32>,
    claimed_at: BTreeMap<ExpiryKind, (Ts, BTreeSet<ExpiryId>)>,
    acked_at: BTreeMap<ExpiryKind, Ts>,
}

/// One pass of a node's housekeeping as the Backend sees it: the claim of a reaper kind or the sweep of a family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PassOf {
    Reaper(ExpiryKind),
    Sweeper(SweepKind),
}

/// A gate that stops the thread of whoever enters it, as a slow section that never awaits would, until the test
/// releases it. It counts the entries, so that a test reads that a pass is inside instead of guessing.
#[derive(Debug)]
pub struct Block {
    state: Mutex<BlockState>,
    released: Condvar,
    entry: Notify,
}

#[derive(Debug)]
struct BlockState {
    entered: usize,
    open: bool,
}

impl Block {
    pub(crate) fn closed() -> Self {
        Self {
            state: Mutex::new(BlockState {
                entered: 0,
                open: false,
            }),
            released: Condvar::new(),
            entry: Notify::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, BlockState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How many entries reached the gate since it was installed.
    pub fn entered(&self) -> usize {
        self.state().entered
    }

    /// Waits until `entries` entries have reached the gate.
    pub async fn until_entered(&self, entries: usize) {
        loop {
            let entry = self.entry.notified();
            let mut entry = std::pin::pin!(entry);
            entry.as_mut().enable();
            if self.entered() >= entries {
                return;
            }
            entry.await;
        }
    }

    /// Lets every entry that waits at the gate, and every later one, through.
    pub fn release(&self) {
        self.state().open = true;
        self.released.notify_all();
    }

    /// Stops the calling thread here until the gate is released. Only a runtime with a worker to spare can
    /// carry a task that enters it.
    pub(crate) fn enter(&self) {
        let mut state = self.state();
        state.entered += 1;
        self.entry.notify_waiters();
        while !state.open {
            state = self
                .released
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// A gate in front of every call that reaches a [`FaultyBackend`](super::FaultyBackend): a call waits at it
/// until the test releases it, and the gate counts the calls that arrived, so that a test reads what was
/// called and when, instead of guessing how many polls a call takes.
#[derive(Debug)]
pub struct Hold {
    arrived: AtomicUsize,
    arrival: Notify,
    abandoned: AtomicUsize,
    abandonment: Notify,
    open: watch::Sender<bool>,
}

impl Hold {
    fn closed() -> Self {
        Self {
            arrived: AtomicUsize::new(0),
            arrival: Notify::new(),
            abandoned: AtomicUsize::new(0),
            abandonment: Notify::new(),
            open: watch::Sender::new(false),
        }
    }

    /// How many calls reached the gate since it was installed.
    pub fn calls(&self) -> usize {
        self.arrived.load(Ordering::SeqCst)
    }

    /// Waits until `calls` calls have reached the gate.
    pub async fn until_calls(&self, calls: usize) {
        loop {
            let arrival = self.arrival.notified();
            let mut arrival = std::pin::pin!(arrival);
            arrival.as_mut().enable();
            if self.calls() >= calls {
                return;
            }
            arrival.await;
        }
    }

    /// How many calls were dropped while they waited at the gate, as a task that was aborted drops its call.
    pub fn abandoned(&self) -> usize {
        self.abandoned.load(Ordering::SeqCst)
    }

    /// Waits until `calls` calls have been dropped while they waited at the gate.
    pub async fn until_abandoned(&self, calls: usize) {
        loop {
            let abandonment = self.abandonment.notified();
            let mut abandonment = std::pin::pin!(abandonment);
            abandonment.as_mut().enable();
            if self.abandoned() >= calls {
                return;
            }
            abandonment.await;
        }
    }

    /// Lets every call that waits at the gate, and every later one, through.
    pub fn release(&self) {
        self.open.send_replace(true);
    }

    pub(crate) async fn pass(&self) {
        self.arrived.fetch_add(1, Ordering::SeqCst);
        self.arrival.notify_waiters();
        let mut waiting = Waiting(Some(self));
        let mut open = self.open.subscribe();
        drop(open.wait_for(|open| *open).await);
        waiting.0 = None;
    }
}

/// A call at the gate that is still waiting: dropped so, it counts as abandoned.
struct Waiting<'hold>(Option<&'hold Hold>);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if let Some(hold) = self.0 {
            hold.abandoned.fetch_add(1, Ordering::SeqCst);
            hold.abandonment.notify_waiters();
        }
    }
}

/// What a call injected as a fault fails with, as the source of the `BackendError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InjectedFault {
    #[error("the backend is unavailable (injected fault)")]
    Unavailable,
    #[error("the answer was lost on its way back (injected fault)")]
    AnswerLost,
}

/// How the next call reaches the wrapped Backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Delivery {
    /// Not at all: the call fails as not executed.
    Unavailable,
    Once,
    /// The call executes, its reply is lost and it is retried: it executes again and returns the second result.
    Twice,
}

/// Whether the caller of a claim receives what it claimed, or dies right after claiming.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClaimFate {
    Kept,
    Dropped,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotificationDelivery {
    #[default]
    Delivered,
    Dropped,
}

impl Faults {
    /// From now on the time a sample call is admitted at is the time its admission answered, not the time the
    /// test set: for Backends whose shards do not read one clock.
    pub fn follow_stamped_times(&self) {
        self.follows_stamped_times.store(true, Ordering::SeqCst);
    }

    pub(crate) fn follows_stamped_times(&self) -> bool {
        self.follows_stamped_times.load(Ordering::SeqCst)
    }

    /// The next `calls` calls fail with `NotExecuted` without reaching the wrapped Backend.
    pub fn make_unavailable(&self, calls: u32) {
        self.plan().unavailable_calls = calls;
    }

    /// The next `looks` looks for a live call answer that more calls follow, without reaching the wrapped Backend,
    /// as a shard whose index of calls in flight holds many calls that ended would.
    pub fn page_looks(&self, looks: u32) {
        self.plan().unfinished_looks = looks;
    }

    pub(crate) fn take_unfinished_look(&self) -> bool {
        take_one(&mut self.plan().unfinished_looks)
    }

    /// The next `calls` calls that reach the wrapped Backend execute twice, as a network retry would.
    pub fn duplicate(&self, calls: u32) {
        self.plan().duplicated_calls = calls;
    }

    /// The next `claims` successful `claim_invocations` or `claim_expired` calls execute and return nothing, as
    /// if the claiming node died before acting on what it claimed.
    pub fn drop_claims(&self, claims: u32) {
        self.plan().dropped_claims = claims;
    }

    /// Subscriptions, including those already open, receive no notifications until
    /// [`deliver_notifications`](Self::deliver_notifications).
    pub fn drop_notifications(&self) {
        self.plan().notifications = NotificationDelivery::Dropped;
    }

    pub fn deliver_notifications(&self) {
        self.plan().notifications = NotificationDelivery::Delivered;
    }

    /// Closes a gate in front of every later call: each waits there until the returned [`Hold`] is released.
    /// Installing a gate replaces the one installed before.
    pub fn hold_calls(&self) -> Arc<Hold> {
        let hold = Arc::new(Hold::closed());
        self.plan().hold = Some(Arc::clone(&hold));
        hold
    }

    /// Closes a gate in front of every later `subscribe`, which alone waits there until the returned [`Hold`] is
    /// released; every other call passes.
    pub fn hold_subscriptions(&self) -> Arc<Hold> {
        let hold = Arc::new(Hold::closed());
        self.plan().subscription_hold = Some(Arc::clone(&hold));
        hold
    }

    /// Closes a gate in front of every later `append_audit`, which alone waits there until the returned [`Hold`]
    /// is released; every other call passes.
    pub fn hold_audit_appends(&self) -> Arc<Hold> {
        let hold = Arc::new(Hold::closed());
        self.plan().audit_hold = Some(Arc::clone(&hold));
        hold
    }

    /// Closes a gate in front of every later `call`, which alone waits there until the returned [`Hold`] is
    /// released; every other call passes.
    pub fn hold_record_reads(&self) -> Arc<Hold> {
        let hold = Arc::new(Hold::closed());
        self.plan().record_read_hold = Some(Arc::clone(&hold));
        hold
    }

    /// Closes a gate in front of every later `admit_placed`, which alone waits there until the returned [`Hold`]
    /// is released; every other call passes. A request held there has taken the places of its quotas and not yet
    /// admitted its call.
    pub fn hold_admissions(&self) -> Arc<Hold> {
        let hold = Arc::new(Hold::closed());
        self.plan().admission_hold = Some(Arc::clone(&hold));
        hold
    }

    /// Closes a gate in front of every later `delete_contract`, which alone waits there until the returned [`Hold`]
    /// is released; every other call passes. A deletion held there has done everything but write.
    pub fn hold_contract_deletions(&self) -> Arc<Hold> {
        let hold = Arc::new(Hold::closed());
        self.plan().contract_deletion_hold = Some(Arc::clone(&hold));
        hold
    }

    /// Closes a gate in front of every later `group_running`, which alone waits there until the returned [`Hold`]
    /// is released; every other call passes. A claim held there has locked its group limit and not yet counted
    /// the attempts of the other shards.
    pub fn hold_group_counts(&self) -> Arc<Hold> {
        let hold = Arc::new(Hold::closed());
        self.plan().group_count_hold = Some(Arc::clone(&hold));
        hold
    }

    /// Closes a gate in front of every later `dispatch_and_claim_gated` or `claim_invocations_gated` that carries a
    /// room naming an op, which alone waits there until the returned [`Hold`] is released; every other call
    /// passes. A step held there is a send whose lock is taken and whose attempts have not started: it lands late,
    /// when the test releases it, as a step delayed on the network would.
    pub fn hold_limited_steps(&self) -> Arc<Hold> {
        let hold = Arc::new(Hold::closed());
        self.plan().limited_step_hold = Some(Arc::clone(&hold));
        hold
    }

    /// The next `calls` `dispatch_and_claim_gated` or `claim_invocations_gated` calls execute and answer
    /// `Ambiguous`, as a reply lost on the way back would, which replaces the remaining count.
    pub fn lose_step_answers(&self, calls: u32) {
        self.plan().lost_step_answers = calls;
    }

    /// As [`Self::lose_step_answers`], for the calls that carry a room naming an op, which are the ones made under
    /// the lock of a group limit.
    pub fn lose_limited_step_answers(&self, calls: u32) {
        self.plan().lost_limited_step_answers = calls;
    }

    /// The next `calls` `admit_placed` calls fail with `NotExecuted` without reaching the wrapped Backend, which
    /// replaces the remaining count.
    pub fn fail_admissions(&self, calls: u32) {
        self.plan().failed_admissions = calls;
    }

    /// Closes a gate in front of every later pass of `pass`, which alone waits there until the returned [`Hold`] is
    /// released; every other call passes. A reaper pass is its `claim_expired`, a sweeper pass its `sweep`.
    pub fn hold_pass_of(&self, pass: PassOf) -> Arc<Hold> {
        let hold = Arc::new(Hold::closed());
        let _replaced = self.plan().pass_holds.insert(pass, Arc::clone(&hold));
        hold
    }

    /// Stops the thread of every later pass of `pass` at a gate until the returned [`Block`] is released, as a
    /// section of a pass that never awaits would. Every other call passes.
    pub fn block_pass_of(&self, pass: PassOf) -> Arc<Block> {
        let block = Arc::new(Block::closed());
        let _replaced = self.plan().pass_blocks.insert(pass, Arc::clone(&block));
        block
    }

    /// The next `passes` passes of `pass` panic as they begin, which replaces the remaining count of `pass`.
    pub fn panic_pass_of(&self, pass: PassOf, passes: u32) {
        let _replaced = self.plan().pass_panics.insert(pass, passes);
    }

    /// The next `claims` claims of `kind` that take entries panic once the Backend has made them, so that the
    /// entries are held and the claimer never read the answer, which replaces the remaining count of `kind`.
    pub fn panic_after_claim_of(&self, kind: ExpiryKind, claims: u32) {
        let _replaced = self.plan().claim_panics.insert(kind, claims);
    }

    /// Waits until no timed claim or acknowledgement is between the Backend's work and its reading of the
    /// Backend's time, and keeps any from starting while the guard lives. A test that moves the clock it injected
    /// into the wrapped Backend does so holding it, so that a recorded time is the time the call took effect.
    pub async fn hold_clock_still(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.clock_still.lock().await
    }

    /// How many claims of `kind` are still to panic after they were made.
    pub fn claims_to_panic_of(&self, kind: ExpiryKind) -> u32 {
        self.plan().claim_panics.get(&kind).copied().unwrap_or(0)
    }

    /// The Backend's time at the latest claim of `kind` that panicked once it had taken its entries, which is when
    /// the claim ttl of those entries began; none before such a claim.
    pub fn claimed_at_of(&self, kind: ExpiryKind) -> Option<Ts> {
        self.plan().claimed_at.get(&kind).map(|(at, _)| *at)
    }

    /// The Backend's time at the first `ack_expired` of `kind` that named an entry of the latest claim of `kind`
    /// that panicked once it had taken its entries; none before such an acknowledgement. An acknowledgement of
    /// other entries is not timed.
    pub fn acked_at_of(&self, kind: ExpiryKind) -> Option<Ts> {
        self.plan().acked_at.get(&kind).copied()
    }

    /// Whether an `ack_expired` of `kind` naming `ids` is to be timed: it names an entry a claim of `kind` that
    /// panicked took, and none was timed since.
    pub(crate) fn awaits_ack_time(&self, kind: ExpiryKind, ids: &[ExpiryId]) -> bool {
        let plan = self.plan();
        !plan.acked_at.contains_key(&kind) && names_a_claimed_entry(&plan, kind, ids)
    }

    /// Keeps `at` as the ack time of `kind` when `ids` name an entry a claim of it that panicked took and no ack
    /// was timed since: the check and the write are one step, so that of two acks racing for it the one that gets
    /// here first stays.
    pub(crate) fn record_acked_at(&self, kind: ExpiryKind, ids: &[ExpiryId], at: Ts) {
        let mut plan = self.plan();
        if names_a_claimed_entry(&plan, kind, ids) {
            let _kept = plan.acked_at.entry(kind).or_insert(at);
        }
    }

    pub(crate) fn record_claimed_at(&self, kind: ExpiryKind, at: Ts, entries: BTreeSet<ExpiryId>) {
        let _replaced = self.plan().claimed_at.insert(kind, (at, entries));
    }

    pub(crate) fn take_panic_after_claim(&self, kind: ExpiryKind) -> bool {
        self.plan()
            .claim_panics
            .get_mut(&kind)
            .is_some_and(take_one)
    }

    pub(crate) fn pass_hold(&self, pass: PassOf) -> Option<Arc<Hold>> {
        self.plan().pass_holds.get(&pass).cloned()
    }

    pub(crate) fn blocking(&self, pass: PassOf) -> Option<Arc<Block>> {
        self.plan().pass_blocks.get(&pass).cloned()
    }

    pub(crate) fn take_panic(&self, pass: PassOf) -> bool {
        self.plan().pass_panics.get_mut(&pass).is_some_and(take_one)
    }

    pub(crate) fn record_read_hold(&self) -> Option<Arc<Hold>> {
        self.plan().record_read_hold.clone()
    }

    pub(crate) fn admission_hold(&self) -> Option<Arc<Hold>> {
        self.plan().admission_hold.clone()
    }

    pub(crate) fn contract_deletion_hold(&self) -> Option<Arc<Hold>> {
        self.plan().contract_deletion_hold.clone()
    }

    pub(crate) fn group_count_hold(&self) -> Option<Arc<Hold>> {
        self.plan().group_count_hold.clone()
    }

    pub(crate) fn limited_step_hold(&self) -> Option<Arc<Hold>> {
        self.plan().limited_step_hold.clone()
    }

    pub(crate) fn take_lost_step_answer(&self, limited: bool) -> bool {
        let mut plan = self.plan();
        (limited && take_one(&mut plan.lost_limited_step_answers))
            || take_one(&mut plan.lost_step_answers)
    }

    pub(crate) fn take_failed_admission(&self) -> bool {
        take_one(&mut self.plan().failed_admissions)
    }

    pub(crate) fn audit_hold(&self) -> Option<Arc<Hold>> {
        self.plan().audit_hold.clone()
    }

    pub(crate) fn subscription_hold(&self) -> Option<Arc<Hold>> {
        self.plan().subscription_hold.clone()
    }

    pub(crate) fn hold(&self) -> Option<Arc<Hold>> {
        self.plan().hold.clone()
    }

    pub(crate) fn take_delivery(&self) -> Delivery {
        let mut plan = self.plan();
        if take_one(&mut plan.unavailable_calls) {
            Delivery::Unavailable
        } else if take_one(&mut plan.duplicated_calls) {
            Delivery::Twice
        } else {
            Delivery::Once
        }
    }

    pub(crate) fn take_claim_fate(&self) -> ClaimFate {
        if take_one(&mut self.plan().dropped_claims) {
            ClaimFate::Dropped
        } else {
            ClaimFate::Kept
        }
    }

    pub(crate) fn notification_delivery(&self) -> NotificationDelivery {
        self.plan().notifications
    }

    fn plan(&self) -> MutexGuard<'_, FaultPlan> {
        // Every update writes whole counters, so a panic elsewhere while the lock was held leaves a usable plan.
        self.plan.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn take_one(remaining: &mut u32) -> bool {
    let Some(left) = remaining.checked_sub(1) else {
        return false;
    };
    *remaining = left;
    true
}

#[cfg(test)]
#[path = "faults_test.rs"]
mod faults_test;

fn names_a_claimed_entry(plan: &FaultPlan, kind: ExpiryKind, ids: &[ExpiryId]) -> bool {
    plan.claimed_at
        .get(&kind)
        .is_some_and(|(_, entries)| ids.iter().any(|id| entries.contains(id)))
}
