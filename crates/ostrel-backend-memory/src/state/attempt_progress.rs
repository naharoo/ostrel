use ostrel_backend::types::{AttemptProgress, AttemptRecord, AttemptState, CallState, ExpiryKind};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::Ts;

use super::State;
use super::expiry::attempt_entry;
use super::stored_call::{Renewal, Renewed};
use super::time::{TtlError, expires_at};

impl State {
    /// Renews the attempts of a heartbeat, one state per entry in order. A Session holds an attempt while it is
    /// the attempt's Session or holds a registration of the attempt's owning client under the `reg_id` the attempt was
    /// claimed through. A lease ttl that cannot become a lease
    /// end rejects the whole heartbeat before anything is renewed.
    pub(crate) fn progress(
        &mut self,
        entries: &[AttemptProgress],
        now: Ts,
    ) -> Result<Vec<AttemptState>, TtlError> {
        let lease_ends = entries
            .iter()
            .map(|entry| expires_at(now, entry.lease_ttl))
            .collect::<Result<Vec<_>, _>>()?;
        let mut reported_calls = Vec::new();
        let states = entries
            .iter()
            .zip(lease_ends)
            .map(|(entry, lease_expires_at)| {
                self.renew(entry, lease_expires_at, now, &mut reported_calls)
            })
            .collect();
        for call_id in reported_calls {
            self.publish_call_changed(call_id, CallState::Running);
        }
        Ok(states)
    }

    /// Renews one attempt; a call whose report it recorded is added once to `reported_calls`, which the whole
    /// heartbeat announces after its last entry, so that one call is announced once however many of its
    /// branches reported.
    fn renew(
        &mut self,
        entry: &AttemptProgress,
        lease_expires_at: Ts,
        now: Ts,
        reported_calls: &mut Vec<CallId>,
    ) -> AttemptState {
        let attempt_ref = &entry.attempt_ref;
        let renewal = Renewal {
            session_id: entry.session_id.clone(),
            node_id: entry.node_id,
            lease_expires_at,
            report: entry.progress.clone(),
        };
        let membership = &self.membership;
        let holds = |record: &AttemptRecord| {
            record.session_id == entry.session_id
                || membership
                    .held(&record.reg_id, &entry.session_id, now)
                    .is_some_and(|registration| registration.client_id == record.client_id)
        };
        let renewed = self
            .calls
            .get_mut(&attempt_ref.call_id, now)
            .map_or(Renewed::Gone, |stored| {
                stored.renew(attempt_ref, &renewal, &holds, now)
            });
        match renewed {
            Renewed::Gone => AttemptState::Gone,
            Renewed::Live {
                state,
                progress_due,
                reported,
            } => {
                self.expiry.schedule(
                    attempt_entry(ExpiryKind::AttemptLease, attempt_ref),
                    lease_expires_at,
                );
                if let Some(due) = progress_due {
                    self.expiry
                        .schedule(attempt_entry(ExpiryKind::Progress, attempt_ref), due);
                }
                if reported && !reported_calls.contains(&attempt_ref.call_id) {
                    reported_calls.push(attempt_ref.call_id);
                }
                state
            }
        }
    }
}

#[cfg(test)]
#[path = "attempt_progress_test.rs"]
mod attempt_progress_test;
