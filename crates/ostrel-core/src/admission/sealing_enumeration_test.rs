use ostrel_backend::types::NewCall;
use prost::Message as _;

use super::sealing_test::{admitted_under, sampled, with_metadata};
use crate::admission::mod_test::{sealed_fixture, stamped};
use crate::protected_fields::{Observed, Via, deferred, findings};
use crate::test_seal::seal_rig;

/// Every byte an adapter is handed to store `call`.
fn handed_to_an_adapter(call: &NewCall) -> Vec<u8> {
    let mut bytes = call.record.encode_to_vec();
    if let Some(token) = &call.forwarded_token {
        bytes.extend_from_slice(token.expose());
    }
    bytes
}

fn in_the_clear(call: &NewCall) -> [(&'static str, Vec<u8>); 5] {
    [
        ("request", call.record.request.clone()),
        ("forward blob", call.record.forward.clone()),
        ("custom metadata", call.record.metadata.clone()),
        (
            "forwarded token",
            call.forwarded_token
                .as_ref()
                .map(|token| token.expose().to_vec())
                .expect("the call forwards a token"),
        ),
        (
            "span user attributes",
            call.record
                .trace_user_attributes
                .as_ref()
                .map(prost::Message::encode_to_vec)
                .expect("the call keeps user attributes for its spans"),
        ),
    ]
}

#[tokio::test]
async fn no_field_an_admission_writes_reaches_an_adapter_in_the_clear_with_encryption_on() {
    let mut fixture = sealed_fixture("SealedForwarding", stamped()).await;
    sampled(&mut fixture);
    with_metadata(&mut fixture);
    let unsealed = admitted_under(&fixture, None).await;
    let user_token = fixture.request.user_token.clone();
    let mut fixture = sealed_fixture("SealedForwarding", stamped()).await;
    fixture.request.user_token = user_token;
    sampled(&mut fixture);
    with_metadata(&mut fixture);
    let sealed = admitted_under(&fixture, Some(&seal_rig())).await;
    let unsealed_run = handed_to_an_adapter(&unsealed);
    let sealed_run = handed_to_an_adapter(&sealed);

    let seen: Vec<Observed> = in_the_clear(&unsealed)
        .into_iter()
        .map(|(field, plain)| Observed {
            field,
            plain,
            unsealed_run: unsealed_run.clone(),
            sealed_run: sealed_run.clone(),
        })
        .collect();

    assert_eq!(findings(Via::Admission, &seen), Vec::<String>::new());
    for (field, until) in deferred() {
        eprintln!("still in the clear until {until}: {field}");
    }
}
