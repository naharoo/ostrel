use ostrel_backend::BackendError;

use super::DekError;

#[test]
fn a_refused_key_is_invalid_and_names_the_key_and_what_is_wrong() {
    let not_an_id: BackendError = DekError::NotAnId {
        dek_id: "nope".to_owned(),
    }
    .into();
    let expired: BackendError = DekError::NotInTheFuture {
        dek_id: "dek-1".to_owned(),
        expires_at_unix_us: 7,
    }
    .into();

    assert!(
        matches!(&not_an_id, BackendError::Invalid { detail } if detail == "\"nope\" is not a DEK id"),
        "{not_an_id:?}"
    );
    assert!(
        matches!(&expired, BackendError::Invalid { detail }
            if detail == "DEK dek-1 expires at 7 µs, which is not after the Backend's time"),
        "{expired:?}"
    );
}
