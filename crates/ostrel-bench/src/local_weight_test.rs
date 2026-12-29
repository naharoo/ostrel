use super::local_weight;

#[test]
fn an_unset_variable_leaves_the_nodes_drawing_no_group_by_locality() {
    assert_eq!(local_weight(None), Ok(None));
}

#[test]
fn a_number_is_the_weight_and_zero_is_the_nodes_own_default() {
    assert_eq!(local_weight(Some("0")), Ok(Some(0)));
    assert_eq!(local_weight(Some("1000")), Ok(Some(1000)));
}

#[test]
fn what_is_not_a_number_is_refused_with_what_was_asked() {
    assert_eq!(
        local_weight(Some("x")),
        Err("OSTREL_BENCH_LOCAL_GROUP_WEIGHT is `x`, which is not a number".to_owned())
    );
}
