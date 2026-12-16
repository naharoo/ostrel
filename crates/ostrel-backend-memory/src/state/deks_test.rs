use ostrel_backend::types::{DekId, WrappedDek};

use super::*;
use crate::state::test_support::ts;

fn dek(expires_at: i64, key_byte: u8) -> WrappedDek {
    WrappedDek {
        dek_id: DekId::generate().to_string(),
        wrapped_key: vec![key_byte; 4],
        expires_at_unix_us: expires_at,
        ..WrappedDek::default()
    }
}

fn id(dek: &WrappedDek) -> DekId {
    dek.dek_id.parse().expect("generated ids parse")
}

#[test]
fn a_dek_is_kept_until_the_instant_it_expires() {
    let mut state = DeksState::default();
    let kept = dek(1_000, 1);
    state.put(kept.clone(), ts(10)).unwrap();

    assert_eq!(state.get(&id(&kept), ts(999)), Some(kept.clone()));
    assert_eq!(state.get(&id(&kept), ts(1_000)), None);
}

#[test]
fn a_second_put_of_an_id_keeps_the_first() {
    let mut state = DeksState::default();
    let first = dek(1_000, 1);
    let rival = WrappedDek {
        wrapped_key: vec![9; 4],
        ..first.clone()
    };

    state.put(first.clone(), ts(10)).unwrap();
    state.put(rival, ts(10)).unwrap();

    assert_eq!(state.get(&id(&first), ts(10)), Some(first));
}

#[test]
fn an_id_that_expired_can_be_put_again_with_a_new_wrap() {
    let mut state = DeksState::default();
    let first = dek(1_000, 1);
    let again = WrappedDek {
        wrapped_key: vec![9; 4],
        expires_at_unix_us: 5_000,
        ..first.clone()
    };
    state.put(first.clone(), ts(10)).unwrap();

    state.put(again.clone(), ts(1_000)).unwrap();

    assert_eq!(state.get(&id(&first), ts(1_000)), Some(again));
}

#[test]
fn a_dek_that_is_not_an_id_or_does_not_expire_after_now_is_refused_and_not_kept() {
    let mut state = DeksState::default();
    let nameless = WrappedDek {
        dek_id: String::new(),
        ..dek(1_000, 1)
    };
    let expiring_now = dek(10, 1);

    assert_eq!(
        state.put(nameless, ts(10)),
        Err(DekError::NotAnId {
            dek_id: String::new()
        })
    );
    assert_eq!(
        state.put(expiring_now.clone(), ts(10)),
        Err(DekError::NotInTheFuture {
            dek_id: expiring_now.dek_id.clone(),
            expires_at_unix_us: 10
        })
    );
    assert_eq!(state.get(&id(&expiring_now), ts(0)), None);
}

#[test]
fn a_put_drops_every_dek_that_has_expired() {
    let mut state = DeksState::default();
    let old = dek(100, 1);
    state.put(old.clone(), ts(10)).unwrap();

    state.put(dek(1_000, 2), ts(100)).unwrap();

    assert_eq!(state.deks.len(), 1);
    assert_eq!(state.get(&id(&old), ts(0)), None);
}

#[test]
fn a_refusal_is_an_invalid_request_naming_the_dek() {
    let error = BackendError::from(DekError::NotAnId {
        dek_id: "x".to_owned(),
    });

    assert!(
        matches!(error, BackendError::Invalid { ref detail } if detail == "\"x\" is not a DEK id")
    );
}
