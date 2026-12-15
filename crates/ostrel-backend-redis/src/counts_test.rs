use std::collections::BTreeMap;

use super::*;

const CREATE: &str = "acme.orders.v1.Orders/Create";

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn row(fields: &[Value]) -> Value {
    Value::Array(fields.to_vec())
}

fn rows(rows: &[Value]) -> Value {
    Value::Array(rows.to_vec())
}

fn reply(in_flight: &[Value], queues: &[Value], registrations: &[Value]) -> Value {
    Value::Array(vec![
        text("counts"),
        rows(in_flight),
        rows(queues),
        rows(registrations),
    ])
}

fn op() -> OpId {
    CREATE.parse().unwrap()
}

fn group(name: &str) -> GroupName {
    name.parse().unwrap()
}

#[test]
fn a_reply_without_rows_is_the_empty_counts() {
    assert_eq!(
        cluster_counts(reply(&[], &[], &[])).unwrap(),
        ClusterCounts::default()
    );
}

#[test]
fn every_row_is_read_into_its_count() {
    let counts = cluster_counts(reply(
        &[row(&[text(CREATE), Value::Int(3)])],
        &[
            row(&[text(CREATE), text("blue"), Value::Int(2)]),
            row(&[text(CREATE), text("*"), Value::Int(1)]),
        ],
        &[row(&[
            text(CREATE),
            text("blue"),
            Value::Int(4),
            Value::Int(9),
        ])],
    ))
    .unwrap();

    assert_eq!(counts.calls_in_flight, BTreeMap::from([(op(), 3)]));
    assert_eq!(
        counts.queue_depth,
        BTreeMap::from([
            ((op(), QueueGroup::Group(group("blue"))), 2),
            ((op(), QueueGroup::Unassigned), 1),
        ])
    );
    assert_eq!(
        counts.registrations,
        BTreeMap::from([((op(), group("blue")), 4)])
    );
    assert_eq!(
        counts.free_credits,
        BTreeMap::from([((op(), group("blue")), 9)])
    );
}

#[test]
fn a_reply_of_another_shape_is_an_error() {
    assert!(cluster_counts(Value::Array(vec![text("elsewhere")])).is_err());
    assert!(cluster_counts(reply(&[row(&[text(CREATE)])], &[], &[])).is_err());
    assert!(
        cluster_counts(reply(
            &[row(&[text(CREATE), Value::Int(1), Value::Int(2)])],
            &[],
            &[]
        ))
        .is_err()
    );
    assert!(
        cluster_counts(reply(
            &[],
            &[row(&[text(CREATE), text("Not A Group"), Value::Int(1)])],
            &[]
        ))
        .is_err()
    );
    assert!(
        cluster_counts(Value::Array(vec![
            text("counts"),
            rows(&[]),
            rows(&[]),
            rows(&[]),
            rows(&[])
        ]))
        .is_err()
    );
}
