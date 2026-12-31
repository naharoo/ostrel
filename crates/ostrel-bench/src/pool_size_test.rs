use super::pool_size;

#[test]
fn an_unset_variable_leaves_the_nodes_on_their_own_pool_size() {
    assert_eq!(pool_size(None), Ok(None));
}

#[test]
fn a_positive_number_is_the_pool_size() {
    assert_eq!(pool_size(Some("1")), Ok(Some(1)));
    assert_eq!(pool_size(Some("16")), Ok(Some(16)));
}

#[test]
fn zero_and_what_is_not_a_number_are_refused_with_what_was_asked() {
    assert_eq!(
        pool_size(Some("0")),
        Err("OSTREL_BENCH_REDIS_POOL_SIZE is `0`: a pool needs at least one connection".to_owned())
    );
    assert_eq!(
        pool_size(Some("x")),
        Err("OSTREL_BENCH_REDIS_POOL_SIZE is `x`, which is not a number".to_owned())
    );
}
