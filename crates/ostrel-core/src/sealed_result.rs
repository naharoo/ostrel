//! The result a Responder reports, enveloped before the Backend sees it and opened where a party is answered with
//! it. A cached dedup answer is the stored result of the call that produced it, so it keeps that call's
//! associated data and opens for every duplicate it is served to.

use bytes::Bytes;
use ostrel_backend::types::{AppErrorBlob, AttemptResult, CallRecord, CallStatus};
use ostrel_crypto::Purpose;
use ostrel_gateway_proto::detail_code::INVALID_RESPONSE;
use ostrel_gateway_proto::identifiers::Ts;
use ostrel_gateway_proto::ostrel::gateway::v1::{AppError, BranchResult, Outcome, OutcomeCode};
use ostrel_proto::ostrel::internal::v1::CallRecordInit;
use prost::Message as _;

use crate::key_retry::retried_for_a_key;
use crate::node_clock::NodeClock;
use crate::payload_seal::{PayloadSeal, Place, SealFailure};
use crate::responders::Undeliverable;

/// Whose result it is: what the associated data of its envelopes is bound to, with whether the call's policy
/// encrypts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResultHome {
    op_id: String,
    tenant: String,
    encrypt_payloads: bool,
    /// The call's deadline, which bounds how long a key is waited for.
    deadline: Ts,
}

/// The seal a stored result is opened with, and the clock it waits by: a key the provider could not give is asked
/// for again, until the call's deadline, only where there is a clock to wait by.
#[derive(Clone, Copy)]
pub(crate) struct Opening<'a> {
    seal: &'a PayloadSeal,
    clock: Option<&'a NodeClock>,
}

impl<'a> Opening<'a> {
    /// Opens, asking again for a key the provider could not give while the call's time allows it.
    pub(crate) const fn waiting(seal: &'a PayloadSeal, clock: &'a NodeClock) -> Self {
        Self {
            seal,
            clock: Some(clock),
        }
    }

    /// Opens once: whoever reads is told that the key is unavailable and reads again.
    pub(crate) const fn once(seal: &'a PayloadSeal) -> Self {
        Self { seal, clock: None }
    }

    pub(crate) fn is_enabled(&self) -> bool {
        self.seal.is_enabled()
    }
}

impl ResultHome {
    pub(crate) fn of_record(record: &CallRecord) -> Self {
        Self::of_init(&record.init, record.deadline)
    }

    pub(crate) fn of_status(status: &CallStatus) -> Self {
        Self {
            deadline: status.deadline,
            op_id: status.op_id.clone(),
            tenant: status.tenant.clone(),
            encrypt_payloads: status.policy.is_some_and(|policy| policy.encrypt_payloads),
        }
    }

    pub(crate) fn of_init(init: &CallRecordInit, deadline: Ts) -> Self {
        Self {
            deadline,
            op_id: init.op_id.clone(),
            tenant: init.tenant.clone(),
            encrypt_payloads: init
                .policy
                .as_ref()
                .is_some_and(|policy| policy.encrypt_payloads),
        }
    }

    pub(crate) const fn encrypt_payloads(&self) -> bool {
        self.encrypt_payloads
    }

    async fn seal(
        &self,
        seal: &PayloadSeal,
        call_id: &str,
        purpose: Purpose,
        plain: Bytes,
    ) -> Result<Bytes, SealFailure> {
        seal.seal(self.encrypt_payloads, &self.place(call_id, purpose), plain)
            .await
    }

    async fn open(
        &self,
        opening: &Opening<'_>,
        call_id: &str,
        purpose: Purpose,
        stored: Bytes,
    ) -> Result<Bytes, SealFailure> {
        let place = self.place(call_id, purpose);
        let open = || {
            opening
                .seal
                .open(self.encrypt_payloads, &place, stored.clone())
        };
        match opening.clock {
            Some(clock) => retried_for_a_key(clock, self.deadline, open)
                .await
                .map(|retried| retried.value),
            None => open().await,
        }
    }

    pub(crate) fn place<'a>(&'a self, call_id: &'a str, purpose: Purpose) -> Place<'a> {
        Place {
            call_id,
            op_id: &self.op_id,
            tenant: &self.tenant,
            purpose,
            seq: 0,
        }
    }
}

/// `result` with its payload enveloped for the call, as the Backend records it: a response whole, a declared
/// error's `payload` alone. A result without a payload is returned as it is.
pub(crate) async fn seal_result(
    seal: &PayloadSeal,
    home: &ResultHome,
    call_id: &str,
    result: AttemptResult,
) -> Result<AttemptResult, SealFailure> {
    match result {
        AttemptResult::Ok { result } => Ok(AttemptResult::Ok {
            result: home.seal(seal, call_id, Purpose::Result, result).await?,
        }),
        AttemptResult::AppError { err, retryable } => {
            let Ok(error) = err.app_error(retryable) else {
                return Ok(AttemptResult::Failed {
                    detail: "the declared error cannot be read".to_owned(),
                    detail_code: INVALID_RESPONSE.to_owned(),
                });
            };
            let payload = home
                .seal(
                    seal,
                    call_id,
                    Purpose::AppError,
                    Bytes::from(error.payload.clone()),
                )
                .await?;
            Ok(AttemptResult::AppError {
                err: AppErrorBlob(Bytes::from(
                    AppError {
                        payload: payload.to_vec(),
                        ..error
                    }
                    .encode_to_vec(),
                )),
                retryable,
            })
        }
        AttemptResult::Failed { .. } | AttemptResult::Cancelled => Ok(result),
    }
}

/// The response a call kept, opened. An empty response is no envelope: the call kept none.
pub(crate) async fn open_response(
    opening: &Opening<'_>,
    home: &ResultHome,
    call_id: &str,
    stored: Bytes,
) -> Result<Bytes, SealFailure> {
    if stored.is_empty() {
        return Ok(stored);
    }
    home.open(opening, call_id, Purpose::Result, stored).await
}

/// `outcome` with the payload of its declared error opened.
pub(crate) async fn open_outcome(
    opening: &Opening<'_>,
    home: &ResultHome,
    call_id: &str,
    mut outcome: Outcome,
) -> Result<Outcome, SealFailure> {
    if let Some(error) = outcome.app_error.as_mut()
        && !error.payload.is_empty()
    {
        let opened = home
            .open(
                opening,
                call_id,
                Purpose::AppError,
                Bytes::from(std::mem::take(&mut error.payload)),
            )
            .await?;
        error.payload = opened.to_vec();
    }
    Ok(outcome)
}

/// A branch result with its payload and its error's payload opened. A branch that cannot be opened is told as
/// the answer of a call that cannot be opened is, with no payload.
pub(crate) async fn open_branch(
    opening: &Opening<'_>,
    home: &ResultHome,
    call_id: &str,
    branch: BranchResult,
) -> BranchResult {
    let BranchResult {
        group,
        outcome,
        payload,
    } = branch;
    let outcome = outcome.unwrap_or_default();
    let opened = async {
        let payload = open_response(opening, home, call_id, Bytes::from(payload)).await?;
        let outcome = open_outcome(opening, home, call_id, outcome.clone()).await?;
        Ok::<_, SealFailure>((outcome, payload))
    }
    .await;
    match opened {
        Ok((outcome, payload)) => BranchResult {
            group,
            outcome: Some(outcome),
            payload: payload.to_vec(),
        },
        Err(failure) => BranchResult {
            group,
            outcome: Some(unreadable(&outcome, &failure)),
            payload: Vec::new(),
        },
    }
}

/// What a party is told of a finished call whose result cannot be opened: how it ended is kept, what it
/// answered is not.
pub(crate) fn unreadable(outcome: &Outcome, failure: &SealFailure) -> Outcome {
    let why = Undeliverable::of(failure);
    tracing::warn!(%failure, call_id = %outcome.call_id, "the result of a finished call is not delivered: its payloads cannot be opened");
    Outcome {
        code: OutcomeCode::Internal.into(),
        executed: outcome.executed,
        detail: why.to_string(),
        detail_code: why.detail_code().to_owned(),
        attempts: outcome.attempts,
        call_id: outcome.call_id.clone(),
        ..Outcome::default()
    }
}

#[cfg(test)]
#[path = "sealed_result_test.rs"]
mod sealed_result_test;
