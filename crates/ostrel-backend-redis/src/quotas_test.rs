use std::time::Duration;

use ostrel_backend::types::{Admission, QuotaCheck, QuotaTerms, quota_key_hash};
use redis::Value;

use super::*;
use crate::dedup::hex;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};

fn terms(check: &QuotaCheck) -> QuotaTerms {
    QuotaTerms::of(check).unwrap()
}

fn rate(name: &str, rate_per_second: f64, burst: u32) -> QuotaTerms {
    terms(&QuotaCheck::Rate {
        name: name.to_owned(),
        key_hash: quota_key_hash(name, "acme"),
        rate_per_second,
        burst,
    })
}

fn slots(name: &str, max_in_flight: u32) -> QuotaTerms {
    terms(&QuotaCheck::Concurrency {
        name: name.to_owned(),
        key_hash: quota_key_hash(name, "acme"),
        max_in_flight,
    })
}

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn after_the_tag(values: Vec<Value>) -> Fields {
    let mut fields = Fields::new(ScriptName::Admit, Value::Array(values)).unwrap();
    assert_eq!(fields.text().unwrap(), "throttled");
    fields
}

#[test]
fn a_call_without_quotas_sends_a_count_of_zero() {
    assert_eq!(push_args(&[], ScriptArgs::new()), ScriptArgs::new().text(0));
}

#[test]
fn a_rate_quota_is_sent_by_name_key_interval_and_tolerance_in_microseconds() {
    let quota = rate("tenant-rate", 10.0, 3);

    assert_eq!(
        push_args(&[quota], ScriptArgs::new()),
        ScriptArgs::new()
            .text(1)
            .text("rate")
            .text("tenant-rate")
            .text(hex(&quota_key_hash("tenant-rate", "acme")))
            .text(100_000)
            .text(200_000)
    );
}

#[test]
fn a_concurrency_quota_is_sent_by_name_key_and_limit() {
    let quota = slots("tenant-calls", 4);

    assert_eq!(
        push_args(&[quota], ScriptArgs::new()),
        ScriptArgs::new()
            .text(1)
            .text("slots")
            .text("tenant-calls")
            .text(hex(&quota_key_hash("tenant-calls", "acme")))
            .text(4)
            .text(0)
    );
}

#[test]
fn quotas_are_sent_in_the_order_of_the_call() {
    let sent = push_args(
        &[slots("a", 1), rate("b", 1.0, 1)],
        ScriptArgs::new().text("before"),
    );

    assert_eq!(
        sent,
        ScriptArgs::new()
            .text("before")
            .text(2)
            .text("slots")
            .text("a")
            .text(hex(&quota_key_hash("a", "acme")))
            .text(1)
            .text(0)
            .text("rate")
            .text("b")
            .text(hex(&quota_key_hash("b", "acme")))
            .text(1_000_000)
            .text(0)
    );
}

#[test]
fn a_throttled_reply_names_the_quota_and_the_microseconds_to_wait() {
    let mut reply = after_the_tag(vec![
        text("throttled"),
        text("tenant-rate"),
        Value::Int(1_500_000),
    ]);

    assert_eq!(
        throttled(&mut reply).unwrap(),
        Admission::Throttled {
            quota: "tenant-rate".to_owned(),
            retry_after: Duration::from_micros(1_500_000)
        }
    );
    reply.finish().unwrap();
}

#[test]
fn a_throttled_reply_without_its_wait_is_an_unexpected_reply() {
    let mut reply = after_the_tag(vec![text("throttled"), text("tenant-rate")]);

    assert!(throttled(&mut reply).is_err());
}

#[test]
fn a_throttled_reply_with_a_negative_wait_is_an_unexpected_reply() {
    let mut reply = after_the_tag(vec![text("throttled"), text("tenant-rate"), Value::Int(-1)]);

    assert!(throttled(&mut reply).is_err());
}
