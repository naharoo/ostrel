use super::*;
use crate::test_support::{CallFixture, CallSettings};

const TRACE_ID: &str = "0af7651916cd43dd8448eb211c80319c";
const PARENT_ID: &str = "b7ad6b7169203331";

fn parsed(traceparent: &str) -> Result<String, TraceParentError> {
    TraceId::from_traceparent(traceparent).map(|trace_id| trace_id.to_string())
}

#[test]
fn the_trace_id_of_a_valid_traceparent_is_its_second_field() {
    assert_eq!(
        parsed(&format!("00-{TRACE_ID}-{PARENT_ID}-01")),
        Ok(TRACE_ID.to_owned())
    );
}

#[test]
fn the_flags_of_a_traceparent_do_not_matter_to_its_trace_id() {
    assert_eq!(
        parsed(&format!("00-{TRACE_ID}-{PARENT_ID}-00")),
        Ok(TRACE_ID.to_owned())
    );
}

#[test]
fn a_later_version_may_carry_fields_after_the_flags() {
    assert_eq!(
        parsed(&format!(
            "01-{TRACE_ID}-{PARENT_ID}-01-what-the-future-adds"
        )),
        Ok(TRACE_ID.to_owned())
    );
}

#[test]
fn version_zero_carries_nothing_after_the_flags() {
    assert_eq!(
        parsed(&format!("00-{TRACE_ID}-{PARENT_ID}-01-extra")),
        Err(TraceParentError::Shape)
    );
}

#[test]
fn an_empty_traceparent_has_no_fields() {
    assert_eq!(parsed(""), Err(TraceParentError::Shape));
}

#[test]
fn a_traceparent_with_fewer_than_four_fields_has_the_wrong_shape() {
    assert_eq!(
        parsed(&format!("00-{TRACE_ID}-{PARENT_ID}")),
        Err(TraceParentError::Shape)
    );
}

#[test]
fn version_ff_is_refused() {
    assert_eq!(
        parsed(&format!("ff-{TRACE_ID}-{PARENT_ID}-01")),
        Err(TraceParentError::Version)
    );
}

#[test]
fn a_version_that_is_not_two_lowercase_hex_digits_is_refused() {
    for version in ["0", "000", "0g", "0A"] {
        assert_eq!(
            parsed(&format!("{version}-{TRACE_ID}-{PARENT_ID}-01")),
            Err(TraceParentError::Version),
            "version {version:?}"
        );
    }
}

#[test]
fn a_trace_id_of_the_wrong_length_is_refused() {
    assert_eq!(
        parsed("00-abc-def-01"),
        Err(TraceParentError::TraceId),
        "three digits"
    );
    assert_eq!(
        parsed(&format!("00-{TRACE_ID}0-{PARENT_ID}-01")),
        Err(TraceParentError::TraceId),
        "thirty-three digits"
    );
}

#[test]
fn an_all_zero_trace_id_is_refused() {
    assert_eq!(
        parsed(&format!("00-{}-{PARENT_ID}-01", "0".repeat(32))),
        Err(TraceParentError::TraceId)
    );
}

#[test]
fn an_uppercase_trace_id_is_refused() {
    assert_eq!(
        parsed(&format!(
            "00-{}-{PARENT_ID}-01",
            TRACE_ID.to_ascii_uppercase()
        )),
        Err(TraceParentError::TraceId)
    );
}

#[test]
fn a_trace_id_that_is_not_hex_is_refused() {
    assert_eq!(
        parsed(&format!("00-{}-{PARENT_ID}-01", "g".repeat(32))),
        Err(TraceParentError::TraceId)
    );
}

#[test]
fn an_all_zero_parent_id_is_refused() {
    assert_eq!(
        parsed(&format!("00-{TRACE_ID}-{}-01", "0".repeat(16))),
        Err(TraceParentError::ParentId)
    );
}

#[test]
fn a_parent_id_of_the_wrong_length_is_refused() {
    assert_eq!(
        parsed(&format!("00-{TRACE_ID}-b7ad6b716920333-01")),
        Err(TraceParentError::ParentId)
    );
}

#[test]
fn flags_of_the_wrong_length_are_refused() {
    assert_eq!(
        parsed(&format!("00-{TRACE_ID}-{PARENT_ID}-1")),
        Err(TraceParentError::Flags)
    );
    assert_eq!(
        parsed(&format!("00-{TRACE_ID}-{PARENT_ID}-001")),
        Err(TraceParentError::Flags)
    );
}

#[test]
fn a_parent_id_that_is_not_lowercase_hex_is_refused() {
    for parent_id in ["g".repeat(16), PARENT_ID.to_ascii_uppercase()] {
        assert_eq!(
            parsed(&format!("00-{TRACE_ID}-{parent_id}-01")),
            Err(TraceParentError::ParentId),
            "parent id {parent_id:?}"
        );
    }
}

#[test]
fn flags_that_are_not_lowercase_hex_are_refused() {
    for flags in ["0g", "0A"] {
        assert_eq!(
            parsed(&format!("00-{TRACE_ID}-{PARENT_ID}-{flags}")),
            Err(TraceParentError::Flags),
            "flags {flags:?}"
        );
    }
}

#[test]
fn a_later_version_with_exactly_four_fields_is_accepted() {
    assert_eq!(
        parsed(&format!("01-{TRACE_ID}-{PARENT_ID}-01")),
        Ok(TRACE_ID.to_owned())
    );
}

#[test]
fn a_trace_id_shows_its_sixteen_bytes() {
    let trace_id = TraceId::from_traceparent(&format!("00-{TRACE_ID}-{PARENT_ID}-01")).unwrap();
    assert_eq!(
        trace_id.as_bytes(),
        &[
            0x0a, 0xf7, 0x65, 0x19, 0x16, 0xcd, 0x43, 0xdd, 0x84, 0x48, 0xeb, 0x21, 0x1c, 0x80,
            0x31, 0x9c
        ]
    );
}

async fn record_with(traceparent: Option<&str>) -> ostrel_backend::types::CallRecord {
    let mut record = CallFixture::admitted(CallSettings::default())
        .await
        .record()
        .await;
    record.init.trace = traceparent.map(|traceparent| TraceContext {
        traceparent: traceparent.to_owned(),
        ..TraceContext::default()
    });
    record
}

#[tokio::test]
async fn the_trace_of_a_call_is_the_one_its_record_keeps_and_none_where_the_caller_sent_no_usable_one()
 {
    let usable = record_with(Some(
        "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
    ))
    .await;

    assert_eq!(
        TraceId::of_call(&usable).map(|trace| trace.to_string()),
        Some("0af7651916cd43dd8448eb211c80319c".to_owned())
    );
    for unusable in [None, Some(""), Some("garbage")] {
        assert_eq!(
            TraceId::of_call(&record_with(unusable).await),
            None,
            "{unusable:?}"
        );
    }
}
