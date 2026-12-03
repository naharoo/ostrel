//! The one mapping between the Op Policy enums of `ostrel/options.proto` and their typed counterparts in
//! `ostrel-config`, which the effective policy uses. `*_UNSPECIFIED` maps to `None` (the field is absent);
//! a number the proto does not define is returned as the error.

use ostrel_config::{
    CollectPolicy, Delivery, Dispatch, GroupSelectionMode, Jitter, JsonUnknownFields, RetryOn,
};
use ostrel_proto::ostrel::{self as proto, collect, group_selection};

pub(crate) fn dispatch(number: i32) -> Result<Option<Dispatch>, i32> {
    Ok(
        match proto::Dispatch::try_from(number).map_err(|unknown| unknown.0)? {
            proto::Dispatch::Unspecified => None,
            proto::Dispatch::Unicast => Some(Dispatch::Unicast),
            proto::Dispatch::Broadcast => Some(Dispatch::Broadcast),
        },
    )
}

pub(crate) fn delivery(number: i32) -> Result<Option<Delivery>, i32> {
    Ok(
        match proto::Delivery::try_from(number).map_err(|unknown| unknown.0)? {
            proto::Delivery::Unspecified => None,
            proto::Delivery::AtMostOnce => Some(Delivery::AtMostOnce),
            proto::Delivery::AtLeastOnce => Some(Delivery::AtLeastOnce),
        },
    )
}

pub(crate) fn jitter(number: i32) -> Result<Option<Jitter>, i32> {
    Ok(
        match proto::Jitter::try_from(number).map_err(|unknown| unknown.0)? {
            proto::Jitter::Unspecified => None,
            proto::Jitter::None => Some(Jitter::None),
            proto::Jitter::Full => Some(Jitter::Full),
            proto::Jitter::Equal => Some(Jitter::Equal),
        },
    )
}

pub(crate) fn retry_on(number: i32) -> Result<Option<RetryOn>, i32> {
    Ok(
        match proto::RetryOn::try_from(number).map_err(|unknown| unknown.0)? {
            proto::RetryOn::Unspecified => None,
            proto::RetryOn::NoResponders => Some(RetryOn::NoResponders),
            proto::RetryOn::Throttled => Some(RetryOn::Throttled),
            proto::RetryOn::Overloaded => Some(RetryOn::Overloaded),
            proto::RetryOn::AppErrorRetryable => Some(RetryOn::AppErrorRetryable),
            proto::RetryOn::Unavailable => Some(RetryOn::Unavailable),
            proto::RetryOn::ResponderLost => Some(RetryOn::ResponderLost),
            proto::RetryOn::ResponderFailed => Some(RetryOn::ResponderFailed),
            proto::RetryOn::AttemptTimeout => Some(RetryOn::AttemptTimeout),
        },
    )
}

pub(crate) fn group_selection_mode(number: i32) -> Result<Option<GroupSelectionMode>, i32> {
    Ok(
        match group_selection::Mode::try_from(number).map_err(|unknown| unknown.0)? {
            group_selection::Mode::Unspecified => None,
            group_selection::Mode::Any => Some(GroupSelectionMode::Any),
            group_selection::Mode::Preferred => Some(GroupSelectionMode::Preferred),
            group_selection::Mode::Targeted => Some(GroupSelectionMode::Targeted),
        },
    )
}

pub(crate) fn collect_policy(number: i32) -> Result<Option<CollectPolicy>, i32> {
    Ok(
        match collect::Policy::try_from(number).map_err(|unknown| unknown.0)? {
            collect::Policy::Unspecified => None,
            collect::Policy::All => Some(CollectPolicy::All),
            collect::Policy::FirstOk => Some(CollectPolicy::FirstOk),
            collect::Policy::Quorum => Some(CollectPolicy::Quorum),
        },
    )
}

pub(crate) fn json_unknown_fields(number: i32) -> Result<Option<JsonUnknownFields>, i32> {
    Ok(
        match proto::JsonUnknownFields::try_from(number).map_err(|unknown| unknown.0)? {
            proto::JsonUnknownFields::Unspecified => None,
            proto::JsonUnknownFields::Reject => Some(JsonUnknownFields::Reject),
            proto::JsonUnknownFields::Ignore => Some(JsonUnknownFields::Ignore),
        },
    )
}

#[cfg(test)]
#[path = "proto_enums_test.rs"]
mod proto_enums_test;
