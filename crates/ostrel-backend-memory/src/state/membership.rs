use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::ops::Bound;

use ostrel_backend::BackendError;
use ostrel_backend::types::{
    ClaimId, CreditTaken, Cursor, GroupInfo, LeaseState, Page, Paged, RegFilter, RegRenewal,
    Registration, RegistrationInfo, SessionId,
};
use ostrel_gateway_proto::identifiers::{GroupName, OpId, RegId};
use ostrel_values::{NodeId, Ts};

use super::sweep::batch_size;
use super::time::{TtlError, expires_at};

/// A count for each op and group.
pub(crate) type PerGroup = BTreeMap<(OpId, GroupName), u64>;

/// Registrations and their leases. An entry whose lease has ended stays until it is replaced or deregistered,
/// but is absent to every read.
#[derive(Debug, Default)]
pub(crate) struct MembershipState {
    registrations: BTreeMap<RegId, RegistrationLease>,
}

#[derive(Debug, Clone)]
struct RegistrationLease {
    registration: Registration,
    advertised_credits: u32,
    /// The invocations claimed for the registration since it last advertised, which its free credits are less.
    claimed_since_advertised: u32,
    /// What each claim that counted against the credits since they were last advertised took, so that a resent
    /// claim counts once and a claim that took nothing gives its credit back.
    spent_by_claims: BTreeMap<ClaimId, u32>,
    expires_at: Ts,
}

impl RegistrationLease {
    fn is_live(&self, now: Ts) -> bool {
        self.expires_at > now
    }

    fn is_held_by(&self, session: &SessionId, now: Ts) -> bool {
        self.is_live(now) && self.registration.session_id == *session
    }

    fn matches(&self, filter: &RegFilter) -> bool {
        let serves_op = filter
            .op
            .as_ref()
            .is_none_or(|op| self.registration.ops.contains(op));
        let in_group = filter
            .group
            .as_ref()
            .is_none_or(|group| self.registration.group == *group);
        let on_node = filter
            .node
            .is_none_or(|node| self.registration.node_id == node);
        serves_op && in_group && on_node
    }

    fn info(&self) -> RegistrationInfo {
        RegistrationInfo {
            registration: self.registration.clone(),
            advertised_credits: self.advertised_credits,
            expires_at: self.expires_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum MembershipError {
    #[error("registration {reg_id} serves no op")]
    NoOps { reg_id: RegId },
    #[error("registration {reg_id} lists op {op} more than once")]
    RepeatedOp { reg_id: RegId, op: OpId },
    #[error("registration {reg_id} is live with another group or other ops")]
    Redefined { reg_id: RegId },
    #[error("registration {reg_id} has no owning client")]
    NoOwner { reg_id: RegId },
    #[error("registration {reg_id} belongs to another client")]
    OtherOwner { reg_id: RegId },
    #[error("the registrations listing did not hand out cursor {cursor}")]
    ForeignCursor { cursor: Cursor },
    #[error(transparent)]
    Ttl(#[from] TtlError),
}

impl From<MembershipError> for BackendError {
    fn from(error: MembershipError) -> Self {
        match error {
            MembershipError::Redefined { .. } | MembershipError::OtherOwner { .. } => {
                Self::Conflict {
                    detail: error.to_string(),
                }
            }
            MembershipError::NoOwner { .. }
            | MembershipError::NoOps { .. }
            | MembershipError::RepeatedOp { .. }
            | MembershipError::ForeignCursor { .. }
            | MembershipError::Ttl(_) => Self::Invalid {
                detail: error.to_string(),
            },
        }
    }
}

impl MembershipState {
    /// A new registration advertises its whole capacity, as nothing is in flight for it yet. Registering a live
    /// registration again re-binds it to the new Session and node, takes the new capacity, labels and lease ttl,
    /// restarts its lease and keeps its advertised credits; its group and ops cannot change.
    pub(crate) fn register(&mut self, r: Registration, now: Ts) -> Result<(), MembershipError> {
        validate_ops(&r)?;
        if r.client_id.is_empty() {
            return Err(MembershipError::NoOwner { reg_id: r.reg_id });
        }
        let expires_at = expires_at(now, r.lease_ttl)?;
        let live = self
            .registrations
            .get(&r.reg_id)
            .filter(|lease| lease.is_live(now));
        let (advertised_credits, claimed_since_advertised, spent_by_claims) = match live {
            Some(lease) if lease.registration.client_id != r.client_id => {
                return Err(MembershipError::OtherOwner { reg_id: r.reg_id });
            }
            Some(lease)
                if lease.registration.group != r.group || lease.registration.ops != r.ops =>
            {
                return Err(MembershipError::Redefined { reg_id: r.reg_id });
            }
            Some(lease) => (
                lease.advertised_credits,
                lease.claimed_since_advertised,
                lease.spent_by_claims.clone(),
            ),
            None => (r.capacity, 0, BTreeMap::new()),
        };
        self.registrations.insert(
            r.reg_id,
            RegistrationLease {
                registration: r,
                advertised_credits,
                claimed_since_advertised,
                spent_by_claims,
                expires_at,
            },
        );
        Ok(())
    }

    /// Only the Session a live registration is bound to renews it; for anyone else it is gone.
    pub(crate) fn renew(
        &mut self,
        session: &SessionId,
        renewals: &[RegRenewal],
        now: Ts,
    ) -> Result<Vec<LeaseState>, MembershipError> {
        let mut leases = Vec::with_capacity(renewals.len());
        for renewal in renewals {
            let held = self
                .registrations
                .get_mut(&renewal.reg_id)
                .filter(|lease| lease.is_held_by(session, now));
            let state = match held {
                Some(lease) => {
                    lease.expires_at = expires_at(now, lease.registration.lease_ttl)?;
                    lease.advertised_credits = renewal.advertised_credits;
                    lease.claimed_since_advertised = 0;
                    lease.spent_by_claims.clear();
                    LeaseState::Ok {
                        expires_at: lease.expires_at,
                    }
                }
                None => LeaseState::Gone,
            };
            leases.push(state);
        }
        Ok(leases)
    }

    /// The registration, if it is live and bound to `session`.
    pub(crate) fn held(
        &self,
        reg_id: &RegId,
        session: &SessionId,
        now: Ts,
    ) -> Option<&Registration> {
        self.registrations
            .get(reg_id)
            .filter(|lease| lease.is_held_by(session, now))
            .map(|lease| &lease.registration)
    }

    /// The registration as the Backend holds it, live or not, whichever Session holds it.
    pub(crate) fn known(&self, reg_id: &RegId) -> Option<&Registration> {
        self.registrations
            .get(reg_id)
            .map(|lease| &lease.registration)
    }

    /// The ops of the registration if it was live, as their membership changed.
    pub(crate) fn deregister(&mut self, reg_id: &RegId, now: Ts) -> Option<Vec<OpId>> {
        self.registrations
            .remove(reg_id)
            .filter(|lease| lease.is_live(now))
            .map(|lease| lease.registration.ops)
    }

    /// Removes up to `batch` registrations whose lease has ended at `now`, and returns them.
    pub(crate) fn sweep(&mut self, now: Ts, batch: NonZeroU32) -> Vec<Registration> {
        let expired: Vec<RegId> = self
            .registrations
            .iter()
            .filter(|(_, lease)| !lease.is_live(now))
            .map(|(reg_id, _)| *reg_id)
            .take(batch_size(batch))
            .collect();
        expired
            .iter()
            .filter_map(|reg_id| self.registrations.remove(reg_id))
            .map(|lease| lease.registration)
            .collect()
    }

    /// Whether a live registration serves `op`.
    pub(crate) fn serves(&self, op: &OpId, now: Ts) -> bool {
        self.registrations
            .values()
            .any(|lease| lease.is_live(now) && lease.registration.ops.contains(op))
    }

    /// One entry per group with live registrations serving `op`, by group name, with the slice of `asker`.
    pub(crate) fn members(&self, op: &OpId, asker: &NodeId, now: Ts) -> Vec<GroupInfo> {
        let mut groups: BTreeMap<&GroupName, GroupInfo> = BTreeMap::new();
        for lease in self
            .registrations
            .values()
            .filter(|lease| lease.is_live(now) && lease.registration.ops.contains(op))
        {
            let group = &lease.registration.group;
            let info = groups.entry(group).or_insert_with(|| GroupInfo {
                group: group.clone(),
                live_registrations: 0,
                advertised_credits: 0,
                running_attempts: 0,
                local_registrations: 0,
                local_credits: 0,
            });
            info.live_registrations += 1;
            info.advertised_credits += u64::from(lease.advertised_credits);
            if lease.registration.node_id == *asker {
                info.local_registrations += 1;
                info.local_credits += u64::from(lease.advertised_credits);
            }
        }
        groups.into_values().collect()
    }

    /// Whether the registration has advertised a credit that its claims since have not used.
    pub(crate) fn has_free_credit(&self, reg_id: &RegId) -> bool {
        self.registrations
            .get(reg_id)
            .is_some_and(|lease| lease.advertised_credits > lease.claimed_since_advertised)
    }

    /// Takes one credit of the registration for the claim, if the registration is live, held by `session` and has
    /// one left; a claim that holds a credit already is given it again.
    pub(crate) fn take_credit(
        &mut self,
        reg_id: &RegId,
        session: &SessionId,
        claim_id: &ClaimId,
        now: Ts,
    ) -> CreditTaken {
        if self.held(reg_id, session, now).is_none() {
            return CreditTaken::RegistrationNotLive;
        }
        if self.credited(reg_id, claim_id) {
            return CreditTaken::Held;
        }
        if !self.has_free_credit(reg_id) {
            return CreditTaken::NoCredits;
        }
        self.spend(reg_id, claim_id, 1);
        CreditTaken::Taken
    }

    /// Gives back the credits the claim took.
    pub(crate) fn give_credit(&mut self, reg_id: &RegId, claim_id: &ClaimId) {
        if let Some(lease) = self.registrations.get_mut(reg_id)
            && let Some(spent) = lease.spent_by_claims.remove(claim_id)
        {
            lease.claimed_since_advertised = lease.claimed_since_advertised.saturating_sub(spent);
        }
    }

    /// Counts what the claim took against the registration's credits, once.
    pub(crate) fn spend(&mut self, reg_id: &RegId, claim_id: &ClaimId, invocations: u32) {
        if self.credited(reg_id, claim_id) {
            return;
        }
        if let Some(lease) = self.registrations.get_mut(reg_id) {
            lease.claimed_since_advertised =
                lease.claimed_since_advertised.saturating_add(invocations);
            lease.spent_by_claims.insert(claim_id.clone(), invocations);
        }
    }

    /// Lowers what the claim counted to `invocations`, when it counted more.
    pub(crate) fn settle(&mut self, reg_id: &RegId, claim_id: &ClaimId, invocations: u32) {
        if let Some(lease) = self.registrations.get_mut(reg_id)
            && let Some(counted) = lease.spent_by_claims.get_mut(claim_id)
            && *counted > invocations
        {
            lease.claimed_since_advertised = lease
                .claimed_since_advertised
                .saturating_sub(*counted - invocations);
            *counted = invocations;
        }
    }

    fn credited(&self, reg_id: &RegId, claim_id: &ClaimId) -> bool {
        self.registrations
            .get(reg_id)
            .is_some_and(|lease| lease.spent_by_claims.contains_key(claim_id))
    }

    /// The credits the registration has left; zero for one that is not live.
    pub(crate) fn free_credits_of(&self, reg_id: &RegId, now: Ts) -> u32 {
        self.registrations
            .get(reg_id)
            .filter(|lease| lease.is_live(now))
            .map_or(0, |lease| {
                lease
                    .advertised_credits
                    .saturating_sub(lease.claimed_since_advertised)
            })
    }

    /// Counts `invocations` claimed for the registration against the credits it advertised.
    pub(crate) fn use_credits(&mut self, reg_id: &RegId, invocations: usize) {
        if let Some(lease) = self.registrations.get_mut(reg_id) {
            let used = u32::try_from(invocations).unwrap_or(u32::MAX);
            lease.claimed_since_advertised = lease.claimed_since_advertised.saturating_add(used);
        }
    }

    /// The live registrations that serve each op, and the credits they have left, by op and group. A
    /// registration of several ops counts for each; a group has an entry only while it has one.
    pub(crate) fn live_counts(&self, now: Ts) -> (PerGroup, PerGroup) {
        let mut registrations = BTreeMap::new();
        let mut credits = BTreeMap::new();
        for lease in self
            .registrations
            .values()
            .filter(|lease| lease.is_live(now))
        {
            for op in &lease.registration.ops {
                let key = (op.clone(), lease.registration.group.clone());
                *registrations.entry(key.clone()).or_insert(0) += 1;
                *credits.entry(key).or_insert(0) += u64::from(
                    lease
                        .advertised_credits
                        .saturating_sub(lease.claimed_since_advertised),
                );
            }
        }
        (registrations, credits)
    }

    /// Live registrations matching `filter`, by reg id. A page's cursor is the reg id of its last item.
    pub(crate) fn registrations(
        &self,
        filter: &RegFilter,
        page: &Page,
        now: Ts,
    ) -> Result<Paged<RegistrationInfo>, MembershipError> {
        let start = match &page.after {
            Some(cursor) => Bound::Excluded(parse_cursor(cursor)?),
            None => Bound::Unbounded,
        };
        let limit = usize::try_from(page.limit.get()).unwrap_or(usize::MAX);
        let mut matching = self
            .registrations
            .range((start, Bound::Unbounded))
            .map(|(_, lease)| lease)
            .filter(|lease| lease.is_live(now) && lease.matches(filter));
        let items: Vec<RegistrationInfo> = matching
            .by_ref()
            .take(limit)
            .map(RegistrationLease::info)
            .collect();
        let next = matching
            .next()
            .and(items.last())
            .map(|last| cursor_after(&last.registration.reg_id));
        Ok(Paged { items, next })
    }
}

fn validate_ops(r: &Registration) -> Result<(), MembershipError> {
    if r.ops.is_empty() {
        return Err(MembershipError::NoOps { reg_id: r.reg_id });
    }
    let mut seen = BTreeSet::new();
    match r.ops.iter().find(|op| !seen.insert(*op)) {
        Some(op) => Err(MembershipError::RepeatedOp {
            reg_id: r.reg_id,
            op: op.clone(),
        }),
        None => Ok(()),
    }
}

fn parse_cursor(cursor: &Cursor) -> Result<RegId, MembershipError> {
    cursor
        .as_str()
        .parse()
        .map_err(|_not_a_reg_id| MembershipError::ForeignCursor {
            cursor: cursor.clone(),
        })
}

#[expect(
    clippy::expect_used,
    reason = "a reg id is never empty text, so it is always a valid cursor"
)]
fn cursor_after(reg_id: &RegId) -> Cursor {
    Cursor::try_from(reg_id.to_string()).expect("a reg id is never empty")
}

#[cfg(test)]
#[path = "membership_test.rs"]
mod membership_test;
