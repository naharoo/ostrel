use super::*;
use crate::BackendError;

#[test]
fn shards_that_agree_have_the_layout_they_agree_on() {
    assert_eq!(
        agreed_layout(&[Some(5), Some(5), Some(5)]).unwrap(),
        Some(5)
    );
    assert_eq!(agreed_layout(&[None, None]).unwrap(), None);
    assert_eq!(agreed_layout(&[Some(5)]).unwrap(), Some(5));
}

#[test]
fn shards_that_do_not_agree_have_no_layout_and_the_mismatch_is_named() {
    let error = agreed_layout(&[Some(5), None, Some(4)]).unwrap_err();

    assert!(
        matches!(&error, BackendError::Invalid { detail }
            if detail == "the shards do not share one layout: shard 0 has layout 5, shard 1 has none, shard 2 has layout 4"),
        "{error:?}"
    );
}

#[test]
fn no_shard_has_no_layout() {
    assert_eq!(agreed_layout(&[]).unwrap(), None);
}
