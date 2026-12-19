use ostrel_gateway_proto::identifiers::Ts;

use super::*;
use crate::error::RedisBackendError;

const REG_A: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const REG_B: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e70";
const NODE: &str = "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const CREATE: &str = "acme.orders.v1.Orders/Create";
const CANCEL: &str = "acme.orders.v1.Orders/Cancel";

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn op(text: &str) -> OpId {
    text.parse().unwrap()
}

fn page(after: Option<&str>, limit: u32) -> Page {
    Page {
        after: after.map(|cursor| Cursor::try_from(cursor).unwrap()),
        limit: NonZeroU32::new(limit).unwrap(),
    }
}

fn registration(reg_id: &str, ops: &[&str]) -> Registration {
    Registration {
        reg_id: reg_id.parse().unwrap(),
        client_id: "client-a".to_owned(),
        session_id: SessionId::try_from("s1").unwrap(),
        node_id: NODE.parse().unwrap(),
        group: "blue".parse().unwrap(),
        ops: ops.iter().map(|text| op(text)).collect(),
        capacity: 4,
        labels: BTreeMap::from([
            ("zone".to_owned(), "a".to_owned()),
            ("rack".to_owned(), "7".to_owned()),
        ]),
        lease_ttl: Duration::from_secs(30),
        sdk: None,
    }
}

/// A registrations row as the `registrations` script lists it.
fn listed_row(reg_id: &str, labels: &[&str]) -> Value {
    Value::Array(vec![
        text(reg_id),
        text("client-a"),
        text("s1"),
        text(NODE),
        text("blue"),
        Value::Array(vec![text(CREATE)]),
        Value::Int(4),
        Value::Int(2),
        Value::Array(labels.iter().map(|label| text(label)).collect()),
        Value::Int(30_000_000),
        Value::Int(1_000),
        text(""),
    ])
}

fn listed(reg_id: &str) -> RegistrationInfo {
    RegistrationInfo {
        registration: registration(reg_id, &[CREATE]),
        advertised_credits: 2,
        expires_at: Ts::try_from(1_000).unwrap(),
    }
}

fn detail(error: BackendError) -> String {
    let (BackendError::Invalid { detail } | BackendError::Conflict { detail }) = error else {
        panic!("expected an invalid request or a conflict, got {error:?}");
    };
    detail
}

fn internal(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

#[test]
fn register_sends_the_registration_its_owning_client_its_ops_and_its_labels() {
    let r = registration(REG_A, &[CREATE, CANCEL]);

    let args = Registering::new(&r).unwrap().args("ostrel:membership");

    assert_eq!(
        args,
        ScriptArgs::new()
            .text(REG_A)
            .text("client-a")
            .text("s1")
            .text(NODE)
            .text("blue")
            .text("4")
            .text("30000000")
            .text("ostrel:membership")
            .text("2")
            .text(CREATE)
            .text(CANCEL)
            .text("2")
            .text("rack")
            .text("7")
            .text("zone")
            .text("a")
            .text("")
    );
}

#[test]
fn a_registration_without_ops_is_invalid() {
    let r = registration(REG_A, &[]);

    let error = Registering::new(&r).unwrap_err();

    assert!(matches!(error, BackendError::Invalid { .. }), "{error:?}");
    assert_eq!(detail(error), format!("registration {REG_A} serves no op"));
}

#[test]
fn a_registration_listing_an_op_twice_is_invalid() {
    let r = registration(REG_A, &[CREATE, CANCEL, CREATE]);

    let error = Registering::new(&r).unwrap_err();

    assert!(matches!(error, BackendError::Invalid { .. }), "{error:?}");
    assert_eq!(
        detail(error),
        format!("registration {REG_A} lists op {CREATE} more than once")
    );
}

#[test]
fn a_registration_without_an_owning_client_is_invalid() {
    let r = Registration {
        client_id: String::new(),
        ..registration(REG_A, &[CREATE])
    };

    let error = Registering::new(&r).unwrap_err();

    assert!(matches!(error, BackendError::Invalid { .. }), "{error:?}");
    assert_eq!(
        detail(error),
        format!("registration {REG_A} has no owning client")
    );
}

#[test]
fn taking_a_live_registration_of_another_client_is_a_conflict() {
    let r = registration(REG_A, &[CREATE]);

    let error = Registering::new(&r)
        .unwrap()
        .outcome(Value::Array(vec![text("other_owner")]))
        .unwrap_err();

    assert!(matches!(error, BackendError::Conflict { .. }), "{error:?}");
    assert_eq!(
        detail(error),
        format!("registration {REG_A} belongs to another client")
    );
}

#[test]
fn a_registration_with_a_lease_the_backend_cannot_represent_is_invalid() {
    let r = Registration {
        lease_ttl: Duration::ZERO,
        sdk: None,
        ..registration(REG_A, &[CREATE])
    };

    let error = Registering::new(&r).unwrap_err();

    assert_eq!(detail(error), "a ttl must be longer than zero");
}

#[test]
fn a_stored_registration_is_registered() {
    let r = registration(REG_A, &[CREATE]);

    Registering::new(&r)
        .unwrap()
        .outcome(Value::Array(vec![text("registered")]))
        .unwrap();
}

#[test]
fn redefining_a_live_registration_is_a_conflict() {
    let r = registration(REG_A, &[CREATE]);

    let error = Registering::new(&r)
        .unwrap()
        .outcome(Value::Array(vec![text("redefined")]))
        .unwrap_err();

    assert!(matches!(error, BackendError::Conflict { .. }), "{error:?}");
    assert_eq!(
        detail(error),
        format!("registration {REG_A} is live with another group or other ops")
    );
}

#[test]
fn a_registration_lease_ending_beyond_the_time_range_is_invalid() {
    let r = registration(REG_A, &[CREATE]);

    let error = Registering::new(&r)
        .unwrap()
        .outcome(Value::Array(vec![text("beyond_time_range"), Value::Int(3)]))
        .unwrap_err();

    assert_eq!(
        detail(error),
        "a ttl of 30s from 3 ends beyond the backend time range"
    );
}

#[test]
fn an_unknown_register_outcome_is_unexpected() {
    let r = registration(REG_A, &[CREATE]);

    let error = Registering::new(&r)
        .unwrap()
        .outcome(Value::Array(vec![text("perhaps")]))
        .unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "register",
            expected: "a known reply tag",
            found: "\"perhaps\"".to_owned(),
        }
    );
}

#[test]
fn renew_sends_the_session_and_each_renewal_in_order() {
    let renewals = [
        RegRenewal {
            reg_id: REG_B.parse().unwrap(),
            advertised_credits: 3,
        },
        RegRenewal {
            reg_id: REG_A.parse().unwrap(),
            advertised_credits: 0,
        },
    ];

    assert_eq!(
        renew_args(&SessionId::try_from("s1").unwrap(), &renewals),
        ScriptArgs::new()
            .text("s1")
            .text("2")
            .text(REG_B)
            .text("3")
            .text(REG_A)
            .text("0")
    );
}

#[test]
fn reads_one_lease_per_renewal_in_order() {
    let reply = Value::Array(vec![
        text("renewed"),
        Value::Array(vec![
            Value::Array(vec![text("ok"), Value::Int(500)]),
            Value::Array(vec![text("gone")]),
        ]),
    ]);

    assert_eq!(
        leases(reply).unwrap(),
        vec![
            LeaseState::Ok {
                expires_at: Ts::try_from(500).unwrap()
            },
            LeaseState::Gone
        ]
    );
}

#[test]
fn a_renewed_lease_ending_beyond_the_time_range_is_invalid_with_the_stored_lease_ttl() {
    let reply = Value::Array(vec![
        text("beyond_time_range"),
        Value::Int(8),
        Value::Int(2_000_000),
    ]);

    assert_eq!(
        detail(leases(reply).unwrap_err()),
        "a ttl of 2s from 8 ends beyond the backend time range"
    );
}

#[test]
fn an_unknown_lease_state_is_unexpected() {
    let reply = Value::Array(vec![
        text("renewed"),
        Value::Array(vec![Value::Array(vec![text("lost")])]),
    ]);

    assert_eq!(
        internal(&leases(reply).unwrap_err()),
        &RedisBackendError::UnexpectedReply {
            script: "renew",
            expected: "a known reply tag",
            found: "\"lost\"".to_owned(),
        }
    );
}

#[test]
fn an_unknown_renew_outcome_is_unexpected() {
    let error = leases(Value::Array(vec![text("refused")])).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "renew",
            expected: "a known reply tag",
            found: "\"refused\"".to_owned(),
        }
    );
}

#[test]
fn deregister_sends_the_reg_id_and_the_channel() {
    assert_eq!(
        deregister_args(REG_A.parse().unwrap(), "ostrel:membership"),
        ScriptArgs::new().text(REG_A).text("ostrel:membership")
    );
}

#[test]
fn members_sum_the_credits_of_each_groups_live_registrations_and_read_its_running_attempts_by_group_name()
 {
    let reply = Value::Array(vec![
        Value::Array(vec![
            text("green"),
            Value::Int(5),
            Value::Int(0),
            Value::Int(1),
        ]),
        Value::Array(vec![
            text("blue"),
            Value::Int(3),
            Value::Int(2),
            Value::Int(1),
        ]),
        Value::Array(vec![
            text("blue"),
            Value::Int(4),
            Value::Int(2),
            Value::Int(0),
        ]),
    ]);

    assert_eq!(
        group_members(reply).unwrap(),
        vec![
            GroupInfo {
                group: "blue".parse().unwrap(),
                live_registrations: 2,
                advertised_credits: 7,
                running_attempts: 2,
                local_registrations: 1,
                local_credits: 3,
            },
            GroupInfo {
                group: "green".parse().unwrap(),
                live_registrations: 1,
                advertised_credits: 5,
                running_attempts: 0,
                local_registrations: 1,
                local_credits: 5,
            },
        ]
    );
}

#[test]
fn an_op_without_live_registrations_has_no_members() {
    assert_eq!(group_members(Value::Array(Vec::new())).unwrap(), Vec::new());
}

#[test]
fn credits_beyond_a_u32_are_unexpected() {
    let reply = Value::Array(vec![Value::Array(vec![text("blue"), Value::Int(-1)])]);

    assert_eq!(
        internal(&group_members(reply).unwrap_err()),
        &RedisBackendError::UnexpectedReply {
            script: "members",
            expected: "u32",
            found: "int(-1)".to_owned(),
        }
    );
}

#[test]
fn a_listing_asks_for_one_item_more_than_the_page_with_its_filters() {
    let filter = RegFilter {
        op: Some(op(CREATE)),
        group: Some("blue".parse().unwrap()),
        node: None,
    };

    let listing = Listing::new(filter, page(Some(REG_A), 2)).unwrap();

    assert_eq!(
        listing.args(),
        ScriptArgs::new()
            .text(REG_A)
            .text("3")
            .text(CREATE)
            .text("blue")
            .text("")
    );
}

#[test]
fn an_unfiltered_first_page_sends_empty_text_for_what_it_leaves_open() {
    let listing = Listing::new(RegFilter::default(), page(None, u32::MAX)).unwrap();

    assert_eq!(
        listing.args(),
        ScriptArgs::new()
            .text("")
            .text("4294967296")
            .text("")
            .text("")
            .text("")
    );
}

#[test]
fn a_listing_of_one_node_sends_that_node() {
    let filter = RegFilter {
        node: Some(NODE.parse().unwrap()),
        ..RegFilter::default()
    };

    let listing = Listing::new(filter, page(None, 2)).unwrap();

    assert_eq!(
        listing.args(),
        ScriptArgs::new()
            .text("")
            .text("3")
            .text("")
            .text("")
            .text(NODE)
    );
}

#[test]
fn a_registration_declaring_an_sdk_sends_it_after_its_labels() {
    let r = Registration {
        sdk: Some("ostrel-rust/1.4.2".to_owned()),
        ..registration(REG_A, &[CREATE])
    };

    let args = Registering::new(&r).unwrap().args("ostrel:membership");

    assert_eq!(
        args,
        ScriptArgs::new()
            .text(REG_A)
            .text("client-a")
            .text("s1")
            .text(NODE)
            .text("blue")
            .text("4")
            .text("30000000")
            .text("ostrel:membership")
            .text("1")
            .text(CREATE)
            .text("2")
            .text("rack")
            .text("7")
            .text("zone")
            .text("a")
            .text("ostrel-rust/1.4.2")
    );
}

#[test]
fn a_listed_registration_declaring_an_sdk_carries_it() {
    let listing = Listing::new(RegFilter::default(), page(None, 1)).unwrap();
    let Value::Array(mut row) = listed_row(REG_A, &[]) else {
        unreachable!()
    };
    row[11] = text("ostrel-rust/1.4.2");

    let listed = listing.page(Value::Array(vec![Value::Array(row)])).unwrap();

    assert_eq!(
        listed.items[0].registration.sdk,
        Some("ostrel-rust/1.4.2".to_owned())
    );
}

#[test]
fn a_cursor_that_is_not_a_reg_id_is_foreign() {
    let error = Listing::new(RegFilter::default(), page(Some("not-a-cursor"), 2)).unwrap_err();

    assert!(matches!(error, BackendError::Invalid { .. }), "{error:?}");
    assert_eq!(
        detail(error),
        "the registrations listing did not hand out cursor not-a-cursor"
    );
}

#[test]
fn a_page_that_holds_every_listed_registration_has_no_next_page() {
    let listing = Listing::new(RegFilter::default(), page(None, 2)).unwrap();

    let paged = listing
        .page(Value::Array(vec![listed_row(
            REG_A,
            &["zone", "a", "rack", "7"],
        )]))
        .unwrap();

    assert_eq!(
        paged,
        Paged {
            items: vec![listed(REG_A)],
            next: None,
        }
    );
}

#[test]
fn a_full_page_with_more_after_it_continues_after_its_last_reg_id() {
    let listing = Listing::new(RegFilter::default(), page(None, 1)).unwrap();

    let paged = listing
        .page(Value::Array(vec![
            listed_row(REG_A, &["rack", "7", "zone", "a"]),
            listed_row(REG_B, &["rack", "7", "zone", "a"]),
        ]))
        .unwrap();

    assert_eq!(
        paged,
        Paged {
            items: vec![listed(REG_A)],
            next: Some(Cursor::try_from(REG_A).unwrap()),
        }
    );
}

#[test]
fn a_listed_registration_without_a_session_is_unexpected() {
    let listing = Listing::new(RegFilter::default(), page(None, 1)).unwrap();
    let Value::Array(mut row) = listed_row(REG_A, &[]) else {
        unreachable!()
    };
    row[2] = text("");

    let error = listing
        .page(Value::Array(vec![Value::Array(row)]))
        .unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "registrations",
            expected: "a session id",
            found: "\"\"".to_owned(),
        }
    );
}

#[test]
fn a_listed_registration_with_an_unpaired_label_is_unexpected() {
    let listing = Listing::new(RegFilter::default(), page(None, 1)).unwrap();

    let error = listing
        .page(Value::Array(vec![listed_row(REG_A, &["zone"])]))
        .unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "registrations",
            expected: "a string",
            found: "nil".to_owned(),
        }
    );
}

#[test]
fn a_listing_that_is_not_a_list_of_rows_is_unexpected() {
    let listing = Listing::new(RegFilter::default(), page(None, 1)).unwrap();

    let error = listing.page(Value::Array(vec![text(REG_A)])).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "registrations",
            expected: "an array",
            found: format!("bulk-string(<{} bytes>)", REG_A.len()),
        }
    );
}

#[test]
fn a_deregistration_is_read_as_removed_or_absent() {
    assert_eq!(
        deregistration(Value::Array(vec![text("removed")])).unwrap(),
        Deregistration::Removed
    );
    assert_eq!(
        deregistration(Value::Array(vec![text("absent")])).unwrap(),
        Deregistration::Absent
    );
}

#[test]
fn a_deregistration_reply_with_another_tag_or_more_fields_is_an_error() {
    for reply in [
        Value::Array(vec![text("ok")]),
        Value::Array(vec![text("removed"), Value::Int(1)]),
    ] {
        let refused = deregistration(reply).unwrap_err();

        assert!(
            matches!(refused, BackendError::Internal { .. }),
            "{refused:?}"
        );
    }
}
