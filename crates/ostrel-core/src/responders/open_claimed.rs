//! The invocation a node claimed, opened for the responder it is delivered to.

use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::types::{ForwardedToken, Next, Resolve, ResolveReason, ResolveTarget};
use ostrel_crypto::Purpose;
use ostrel_proto::identifiers::Ts;
use ostrel_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};

use super::attempt_live::attempt_is_live;
use super::{Invocation, ResponderSessions};
use crate::admission::admit_retry::{ADMIT_TRY_FLOOR, BACKOFF_FLOOR};
use crate::node_clock::instant_after;
use crate::payload_seal::{Place, SealFailure, carries_request};

const KEY_UNAVAILABLE: &str = "KEY_UNAVAILABLE";
const PAYLOAD_CORRUPT: &str = "PAYLOAD_CORRUPT";

/// Why a claimed invocation is not delivered: its call has been ended for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Undeliverable {
    #[error("the key for the call's payloads is unavailable")]
    KeyUnavailable,
    #[error("a payload of the call is not a valid envelope")]
    Corrupt,
}

impl Undeliverable {
    pub(crate) const fn detail_code(self) -> &'static str {
        match self {
            Self::KeyUnavailable => KEY_UNAVAILABLE,
            Self::Corrupt => PAYLOAD_CORRUPT,
        }
    }

    pub fn of(failure: &SealFailure) -> Self {
        match failure {
            SealFailure::Corrupt(_) => Self::Corrupt,
            SealFailure::KeyUnavailable { .. } | SealFailure::Cipher(_) => Self::KeyUnavailable,
        }
    }
}

/// Why a claimed invocation is not delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NotDelivered {
    /// A payload of it cannot be opened: its call has been ended for it.
    #[error(transparent)]
    Ended(Undeliverable),
    /// The attempt stopped being one the Backend lets run while its payloads were being opened; nothing was ended,
    /// the Backend decides what becomes of the call.
    #[error("the attempt is no longer live: the Backend may have given its call to another")]
    AttemptGone,
}

impl ResponderSessions<'_> {
    /// `claimed` with its request, forward blob, custom metadata and forwarded token opened, as the responder is given them. A
    /// field that cannot be opened ends the call `INTERNAL`, with the detail code the failure names, and the
    /// invocation is not delivered.
    pub async fn open_claimed(&self, claimed: Invocation) -> Result<Invocation, NotDelivered> {
        match self.opened_within_deadline(&claimed).await {
            Ok((opened, waited)) => {
                if waited && !attempt_is_live(self.backend, &claimed.attempt_ref).await {
                    let call_id = claimed.attempt_ref.call_id;
                    tracing::warn!(%call_id, "a claimed invocation is not delivered: its attempt is no longer live after the wait for its key");
                    return Err(NotDelivered::AttemptGone);
                }
                Ok(opened)
            }
            Err(failure) => {
                let undeliverable = Undeliverable::of(&failure);
                let call_id = claimed.attempt_ref.call_id;
                tracing::warn!(%failure, %call_id, "a claimed invocation is not delivered: its payloads cannot be opened");
                self.end_call(&claimed, undeliverable).await;
                Err(NotDelivered::Ended(undeliverable))
            }
        }
    }

    /// [`Self::opened`], asking again after the backoff floor for a key the provider could not give, as against
    /// refused to give, while the wait leaves the admission try floor of the call's time. Whether it waited is
    /// told with the opened invocation: the attempt may have been given up in the meantime.
    async fn opened_within_deadline(
        &self,
        claimed: &Invocation,
    ) -> Result<(Invocation, bool), SealFailure> {
        let mut waited = false;
        loop {
            let failure = match self.opened(claimed.clone()).await {
                Ok(opened) => return Ok((opened, waited)),
                Err(failure) => failure,
            };
            let left = self.time_left_until(claimed.deadline);
            if !failure.is_transient() || left.saturating_sub(BACKOFF_FLOOR) < ADMIT_TRY_FLOOR {
                return Err(failure);
            }
            waited = true;
            let local = self.clock.local();
            if let Some(wake_at) = instant_after(local.now(), BACKOFF_FLOOR) {
                local.sleep_until(wake_at).await;
            }
        }
    }

    fn time_left_until(&self, deadline: Ts) -> Duration {
        let Ok(now) = self.clock.backend_now() else {
            return Duration::ZERO;
        };
        let left = deadline.unix_micros().saturating_sub(now.unix_micros());
        Duration::from_micros(u64::try_from(left).unwrap_or(0))
    }

    async fn opened(&self, mut claimed: Invocation) -> Result<Invocation, SealFailure> {
        let call_id = claimed.attempt_ref.call_id.to_string();
        let op_id = claimed.op.to_string();
        let place = |purpose| Place {
            call_id: &call_id,
            op_id: &op_id,
            tenant: &claimed.tenant,
            purpose,
            seq: 0,
        };
        let encrypt = claimed.encrypt_payloads;
        let payload = if carries_request(claimed.exchange_pattern) {
            Some(
                self.seal
                    .open(encrypt, &place(Purpose::Request), claimed.payload.clone())
                    .await?,
            )
        } else {
            None
        };
        let forward = self
            .seal
            .open(encrypt, &place(Purpose::Forward), claimed.forward.clone())
            .await?;
        let metadata = self
            .seal
            .open(encrypt, &place(Purpose::Metadata), claimed.metadata.clone())
            .await?;
        let token = match &claimed.forwarded_token {
            Some(token) => Some(
                self.seal
                    .open(encrypt, &place(Purpose::Token), token.expose().clone())
                    .await?,
            ),
            None => None,
        };
        if let Some(payload) = payload {
            claimed.payload = payload;
        }
        claimed.forward = forward;
        claimed.metadata = metadata;
        claimed.forwarded_token = token.map(|token: Bytes| ForwardedToken::new(token));
        Ok(claimed)
    }

    async fn end_call(&self, claimed: &Invocation, undeliverable: Undeliverable) {
        end_undeliverable(
            self.backend,
            ResolveTarget::Attempt(claimed.attempt_ref.clone()),
            undeliverable,
        )
        .await;
    }
}

/// Ends what `target` names `INTERNAL` with the detail code `undeliverable` names, for a payload of the call that
/// cannot be opened. A claimed attempt is ended as itself: ending its call instead leaves the call waiting for an
/// attempt its Responder never heard of, until the attempt's lease expires.
pub async fn end_undeliverable(
    backend: &dyn ostrel_backend::Backend,
    target: ResolveTarget,
    undeliverable: Undeliverable,
) {
    let ended = Resolve {
        reason: ResolveReason::Fail {
            outcome: Outcome {
                code: OutcomeCode::Internal.into(),
                detail: undeliverable.to_string(),
                detail_code: undeliverable.detail_code().to_owned(),
                ..Outcome::default()
            },
        },
        target: target.clone(),
        next: Next::Final,
    };
    if let Err(error) = backend.resolve(ended).await {
        tracing::warn!(%error, ?target, "a call whose payloads cannot be opened could not be ended; its attempt ends with its lease");
    }
}

#[cfg(test)]
#[path = "open_claimed_test.rs"]
mod open_claimed_test;
