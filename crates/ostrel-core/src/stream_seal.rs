//! The items of a stream channel, enveloped before the Backend holds them and opened after it hands them back.

use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::types::StreamDirection;
use ostrel_crypto::Purpose;
use ostrel_proto::identifiers::{CallId, OpId, Ts};

use crate::admission::admit_retry::{ADMIT_TRY_FLOOR, BACKOFF_FLOOR};
use crate::node_clock::{NodeClock, instant_after};
use crate::payload_seal::{PayloadSeal, Place, SealFailure};

/// What an item's envelope is bound to besides its direction and seq: the call, op and tenant it belongs to,
/// whether the op encrypts its payloads, and the call's deadline, which bounds how long a key is waited for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelPlace {
    pub call_id: CallId,
    pub op: OpId,
    pub tenant: String,
    pub encrypt_payloads: bool,
    pub deadline: Ts,
}

/// Seals and opens the items of a channel with the node's seal, asking again for a key the provider could not
/// give while the call's time allows it.
#[derive(Clone, Copy)]
pub struct StreamSealer<'a> {
    seal: &'a PayloadSeal,
    clock: &'a NodeClock,
}

impl std::fmt::Debug for StreamSealer<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamSealer")
            .field("seal", &self.seal)
            .finish_non_exhaustive()
    }
}

impl<'a> StreamSealer<'a> {
    pub const fn new(seal: &'a PayloadSeal, clock: &'a NodeClock) -> Self {
        Self { seal, clock }
    }

    /// The envelope of item `seq` of the channel going `direction`.
    pub async fn seal_item(
        &self,
        place: &ChannelPlace,
        direction: StreamDirection,
        seq: u64,
        plaintext: Bytes,
    ) -> Result<Bytes, SealFailure> {
        let call_id = place.call_id.to_string();
        let op_id = place.op.to_string();
        let at = bound_to(&call_id, &op_id, place, direction, seq);
        self.retried(place.deadline, || {
            self.seal
                .seal(place.encrypt_payloads, &at, plaintext.clone())
        })
        .await
    }

    /// Item `seq` of the channel going `direction`, out of the envelope the Backend held.
    pub async fn open_item(
        &self,
        place: &ChannelPlace,
        direction: StreamDirection,
        seq: u64,
        stored: Bytes,
    ) -> Result<Bytes, SealFailure> {
        let call_id = place.call_id.to_string();
        let op_id = place.op.to_string();
        let at = bound_to(&call_id, &op_id, place, direction, seq);
        self.retried(place.deadline, || {
            self.seal.open(place.encrypt_payloads, &at, stored.clone())
        })
        .await
    }

    /// Runs `step` again after the backoff floor for as long as it fails for a key that may still come and the
    /// wait leaves the admission try floor of the call's time.
    async fn retried<F, Fut>(&self, deadline: Ts, step: F) -> Result<Bytes, SealFailure>
    where
        F: Fn() -> Fut,
        Fut: Future<Output = Result<Bytes, SealFailure>>,
    {
        loop {
            let failure = match step().await {
                Ok(done) => return Ok(done),
                Err(failure) => failure,
            };
            let left = self.time_left_until(deadline);
            if !failure.is_transient() || left.saturating_sub(BACKOFF_FLOOR) < ADMIT_TRY_FLOOR {
                return Err(failure);
            }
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
}

fn bound_to<'a>(
    call_id: &'a str,
    op_id: &'a str,
    place: &'a ChannelPlace,
    direction: StreamDirection,
    seq: u64,
) -> Place<'a> {
    Place {
        call_id,
        op_id,
        tenant: &place.tenant,
        purpose: match direction {
            StreamDirection::Up => Purpose::ItemUp,
            StreamDirection::Down => Purpose::ItemDown,
        },
        seq,
    }
}

#[cfg(test)]
#[path = "stream_seal_test.rs"]
mod stream_seal_test;
