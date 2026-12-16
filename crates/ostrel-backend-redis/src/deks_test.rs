use ostrel_backend::types::{DekId, WrappedDek};

use super::*;

fn dek(expires_at: i64) -> WrappedDek {
    WrappedDek {
        dek_id: DekId::generate().to_string(),
        wrapped_key: vec![3; 8],
        master_key_id: "pk-1".to_owned(),
        expires_at_unix_us: expires_at,
        ..WrappedDek::default()
    }
}

fn reply(tag: &str, rest: Vec<Value>) -> Value {
    let mut values = vec![Value::BulkString(tag.as_bytes().to_vec())];
    values.extend(rest);
    Value::Array(values)
}

#[test]
fn a_put_sends_the_id_the_expiry_and_the_encoding() {
    let wrapped = dek(2_000);

    let put = DekPut::new(&wrapped).unwrap();

    assert_eq!(
        put.args(),
        &ScriptArgs::new()
            .text(&wrapped.dek_id)
            .text(2_000)
            .bytes(&wrapped.encode_to_vec())
    );
}

#[test]
fn a_dek_that_is_not_an_id_is_refused() {
    for dek_id in ["", "nope", "c_018f6b2a-0000-7000-8000-000000000001"] {
        let wrapped = WrappedDek {
            dek_id: dek_id.to_owned(),
            ..dek(2_000)
        };

        assert_eq!(
            DekPut::new(&wrapped),
            Err(DekError::NotAnId {
                dek_id: dek_id.to_owned()
            })
        );
    }
}

#[test]
fn an_expiry_before_the_epoch_or_beyond_the_time_range_is_refused() {
    for expires_at in [-1, i64::MAX] {
        let wrapped = dek(expires_at);

        assert_eq!(
            DekPut::new(&wrapped),
            Err(DekError::ExpiryOutOfRange {
                dek_id: wrapped.dek_id.clone(),
                expires_at_unix_us: expires_at
            })
        );
    }
}

#[test]
fn a_put_the_script_accepted_is_ok() {
    let put = DekPut::new(&dek(2_000)).unwrap();

    assert!(put.outcome(reply("ok", vec![])).is_ok());
}

#[test]
fn a_put_the_script_found_expired_is_invalid_naming_the_dek() {
    let wrapped = dek(2_000);
    let put = DekPut::new(&wrapped).unwrap();

    let error = put.outcome(reply("not_in_the_future", vec![])).unwrap_err();

    assert!(
        matches!(&error, BackendError::Invalid { detail } if *detail == format!(
            "DEK {} expires at 2000 µs, which is not after the Backend's time",
            wrapped.dek_id
        )),
        "{error:?}"
    );
}

#[test]
fn a_put_reply_with_an_unknown_tag_or_more_fields_is_an_error() {
    let put = DekPut::new(&dek(2_000)).unwrap();

    assert!(put.outcome(reply("what", vec![])).is_err());
    assert!(
        put.outcome(reply("ok", vec![Value::BulkString(b"extra".to_vec())]))
            .is_err()
    );
}

#[test]
fn a_read_sends_the_id() {
    let id = DekId::generate();

    assert_eq!(dek_args(&id), ScriptArgs::new().text(id));
}

#[test]
fn an_absent_dek_reads_as_none() {
    assert_eq!(stored_dek(reply("absent", vec![])).unwrap(), None);
}

#[test]
fn a_stored_dek_reads_back_whole() {
    let wrapped = dek(2_000);

    let read = stored_dek(reply(
        "dek",
        vec![Value::BulkString(wrapped.encode_to_vec())],
    ))
    .unwrap();

    assert_eq!(read, Some(wrapped));
}

#[test]
fn a_stored_dek_that_does_not_decode_is_an_internal_error() {
    let error = stored_dek(reply(
        "dek",
        vec![Value::BulkString(vec![0xff, 0xff, 0xff])],
    ))
    .unwrap_err();

    assert!(matches!(error, BackendError::Internal { .. }), "{error:?}");
}

#[test]
fn a_read_reply_with_an_unknown_tag_is_an_error() {
    assert!(stored_dek(reply("what", vec![])).is_err());
}
