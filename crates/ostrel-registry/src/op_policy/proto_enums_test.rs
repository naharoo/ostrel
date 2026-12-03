use ostrel_config::{
    CollectPolicy, Delivery, Dispatch, GroupSelectionMode, Jitter, JsonUnknownFields, RetryOn,
};

use super::*;

const UNDEFINED: i32 = 99;

#[test]
fn dispatch_maps_every_value_and_unspecified_is_absent() {
    assert_eq!(dispatch(0), Ok(None));
    assert_eq!(dispatch(1), Ok(Some(Dispatch::Unicast)));
    assert_eq!(dispatch(2), Ok(Some(Dispatch::Broadcast)));
}

#[test]
fn delivery_maps_every_value_and_unspecified_is_absent() {
    assert_eq!(delivery(0), Ok(None));
    assert_eq!(delivery(1), Ok(Some(Delivery::AtMostOnce)));
    assert_eq!(delivery(2), Ok(Some(Delivery::AtLeastOnce)));
}

#[test]
fn jitter_maps_every_value_and_unspecified_is_absent() {
    assert_eq!(jitter(0), Ok(None));
    assert_eq!(jitter(1), Ok(Some(Jitter::None)));
    assert_eq!(jitter(2), Ok(Some(Jitter::Full)));
    assert_eq!(jitter(3), Ok(Some(Jitter::Equal)));
}

#[test]
fn retry_on_maps_every_value_and_unspecified_is_absent() {
    let mapped: Vec<Result<Option<RetryOn>, i32>> = (0..=8).map(retry_on).collect();

    assert_eq!(
        mapped,
        [
            Ok(None),
            Ok(Some(RetryOn::NoResponders)),
            Ok(Some(RetryOn::Throttled)),
            Ok(Some(RetryOn::Overloaded)),
            Ok(Some(RetryOn::AppErrorRetryable)),
            Ok(Some(RetryOn::Unavailable)),
            Ok(Some(RetryOn::ResponderLost)),
            Ok(Some(RetryOn::ResponderFailed)),
            Ok(Some(RetryOn::AttemptTimeout)),
        ]
    );
}

#[test]
fn group_selection_mode_maps_every_value_and_unspecified_is_absent() {
    assert_eq!(group_selection_mode(0), Ok(None));
    assert_eq!(group_selection_mode(1), Ok(Some(GroupSelectionMode::Any)));
    assert_eq!(
        group_selection_mode(2),
        Ok(Some(GroupSelectionMode::Preferred))
    );
    assert_eq!(
        group_selection_mode(3),
        Ok(Some(GroupSelectionMode::Targeted))
    );
}

#[test]
fn collect_policy_maps_every_value_and_unspecified_is_absent() {
    assert_eq!(collect_policy(0), Ok(None));
    assert_eq!(collect_policy(1), Ok(Some(CollectPolicy::All)));
    assert_eq!(collect_policy(2), Ok(Some(CollectPolicy::FirstOk)));
    assert_eq!(collect_policy(3), Ok(Some(CollectPolicy::Quorum)));
}

#[test]
fn json_unknown_fields_maps_every_value_and_unspecified_is_absent() {
    assert_eq!(json_unknown_fields(0), Ok(None));
    assert_eq!(json_unknown_fields(1), Ok(Some(JsonUnknownFields::Reject)));
    assert_eq!(json_unknown_fields(2), Ok(Some(JsonUnknownFields::Ignore)));
}

#[test]
fn numbers_the_proto_does_not_define_are_returned_as_the_error() {
    assert_eq!(dispatch(UNDEFINED), Err(UNDEFINED));
    assert_eq!(delivery(-1), Err(-1));
    assert_eq!(jitter(4), Err(4));
    assert_eq!(retry_on(9), Err(9));
    assert_eq!(group_selection_mode(4), Err(4));
    assert_eq!(collect_policy(4), Err(4));
    assert_eq!(json_unknown_fields(3), Err(3));
}
