//! The fields of a new call that are user data, enveloped before the Backend sees them.

use bytes::Bytes;
use ostrel_backend::types::{ForwardedToken, NewCall};
use ostrel_crypto::Purpose;
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use prost::Message as _;

use crate::payload_seal::{PayloadSeal, Place, SealFailure};

/// Envelopes the request, the forward blob, the forwarded token and the span user attributes of `call` for the
/// op's stored policy. A call that streams carries no request in its record, so there is none to seal.
pub(super) async fn seal_call(
    seal: &PayloadSeal,
    call: &mut NewCall,
    exchange_pattern: ExchangePattern,
) -> Result<(), SealFailure> {
    let encrypt = call
        .record
        .policy
        .as_ref()
        .is_some_and(|policy| policy.encrypt_payloads);
    let call_id = call.record.call_id.clone();
    let op_id = call.record.op_id.clone();
    let tenant = call.record.tenant.clone();
    let place = |purpose| Place {
        call_id: &call_id,
        op_id: &op_id,
        tenant: &tenant,
        purpose,
        seq: 0,
    };
    if carries_request(exchange_pattern) {
        let request = std::mem::take(&mut call.record.request);
        call.record.request = seal
            .seal(encrypt, &place(Purpose::Request), Bytes::from(request))
            .await?
            .to_vec();
    }
    let forward = std::mem::take(&mut call.record.forward);
    call.record.forward = seal
        .seal(encrypt, &place(Purpose::Forward), Bytes::from(forward))
        .await?
        .to_vec();
    if let Some(token) = call.forwarded_token.take() {
        let sealed = seal
            .seal(encrypt, &place(Purpose::Token), token.expose().clone())
            .await?;
        call.forwarded_token = Some(ForwardedToken::new(sealed));
    }
    if seal.seals(Purpose::UserAttributes, encrypt)
        && let Some(attributes) = call.record.trace_user_attributes.take()
    {
        let sealed = seal
            .seal(
                encrypt,
                &place(Purpose::UserAttributes),
                Bytes::from(attributes.encode_to_vec()),
            )
            .await?;
        call.record.sealed_trace_user_attributes = sealed.to_vec();
    }
    Ok(())
}

#[cfg(test)]
#[path = "sealing_test.rs"]
mod sealing_test;

/// Whether the record of a call of this exchange pattern holds the request, as against item 1 of a stream.
pub(crate) const fn carries_request(exchange_pattern: ExchangePattern) -> bool {
    match exchange_pattern {
        ExchangePattern::StreamRequest | ExchangePattern::Channel => false,
        ExchangePattern::Unspecified
        | ExchangePattern::RequestResponse
        | ExchangePattern::RequestStream => true,
    }
}
