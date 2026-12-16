use ostrel_backend::BackendError;

use super::*;

const FIRST: &str = "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const SECOND: &str = "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e70";

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn reply(words: &[&str]) -> Value {
    Value::Array(words.iter().map(|word| text(word)).collect())
}

fn acquiring() -> Acquiring {
    Acquiring::new(FIRST.parse().unwrap(), Duration::from_secs(10)).unwrap()
}

#[test]
fn a_request_sends_the_node_and_its_ttl_in_microseconds() {
    assert_eq!(
        acquiring().args(),
        ScriptArgs::new().text(FIRST).text("10000000")
    );
}

#[test]
fn a_release_sends_the_node() {
    assert_eq!(
        release_args(FIRST.parse().unwrap()),
        ScriptArgs::new().text(FIRST)
    );
}

#[test]
fn a_ttl_the_backend_cannot_represent_is_invalid() {
    let error = Acquiring::new(FIRST.parse().unwrap(), Duration::from_nanos(1_500)).unwrap_err();

    assert!(matches!(error, BackendError::Invalid { .. }), "{error:?}");
}

#[test]
fn a_granted_lease_is_held() {
    assert_eq!(
        acquiring().outcome(reply(&["held"])).unwrap(),
        SamplerLease::Held
    );
}

#[test]
fn a_lease_of_another_node_names_its_holder() {
    assert_eq!(
        acquiring().outcome(reply(&["held_by", SECOND])).unwrap(),
        SamplerLease::HeldBy(SECOND.parse().unwrap())
    );
}

#[test]
fn a_reply_of_another_shape_is_an_error() {
    assert!(acquiring().outcome(reply(&["elsewhere"])).is_err());
    assert!(acquiring().outcome(reply(&["held", "extra"])).is_err());
    assert!(acquiring().outcome(reply(&["held_by"])).is_err());
}
