use std::collections::BTreeMap;

use super::*;

fn registration() -> Registration {
    Registration {
        reg_id: RegId::generate(),
        client_id: "client-a".to_owned(),
        session_id: SessionId::try_from("session-a").unwrap(),
        node_id: NodeId::generate(),
        group: "default".parse().unwrap(),
        ops: vec![
            "acme.orders.v1.Orders/Create".parse().unwrap(),
            "acme.orders.v1.Orders/Ship".parse().unwrap(),
        ],
        capacity: 2,
        labels: BTreeMap::new(),
        lease_ttl: Duration::from_secs(30),
        sdk: None,
    }
}

#[test]
fn a_registration_with_an_owner_and_distinct_ops_is_accepted() {
    assert_eq!(check_registration(&registration()), Ok(()));
}

#[test]
fn a_registration_without_an_owning_client_is_refused_before_its_ops_are_looked_at() {
    let nobody = Registration {
        client_id: String::new(),
        ops: Vec::new(),
        ..registration()
    };

    assert_eq!(
        check_registration(&nobody),
        Err(MembershipError::NoOwner {
            reg_id: nobody.reg_id
        })
    );
}

#[test]
fn a_registration_that_serves_no_op_is_refused() {
    let none = Registration {
        ops: Vec::new(),
        ..registration()
    };

    assert_eq!(
        check_registration(&none),
        Err(MembershipError::NoOps {
            reg_id: none.reg_id
        })
    );
}

#[test]
fn a_registration_that_lists_an_op_twice_is_refused_naming_it() {
    let twice = registration();
    let repeated = Registration {
        ops: vec![
            twice.ops[0].clone(),
            twice.ops[1].clone(),
            twice.ops[0].clone(),
        ],
        ..twice
    };

    assert_eq!(
        check_registration(&repeated),
        Err(MembershipError::RepeatedOp {
            reg_id: repeated.reg_id,
            op: repeated.ops[0].clone()
        })
    );
}

#[test]
fn a_redefinition_and_a_foreign_owner_are_conflicts_and_the_rest_are_invalid() {
    let reg_id = RegId::generate();
    let cursor = Cursor::try_from("not-a-reg-id".to_owned()).unwrap();

    assert!(matches!(
        BackendError::from(MembershipError::Redefined { reg_id }),
        BackendError::Conflict { .. }
    ));
    assert!(matches!(
        BackendError::from(MembershipError::OtherOwner { reg_id }),
        BackendError::Conflict { .. }
    ));
    for invalid in [
        MembershipError::NoOwner { reg_id },
        MembershipError::NoOps { reg_id },
        MembershipError::ForeignCursor { cursor },
    ] {
        assert!(
            matches!(
                BackendError::from(invalid.clone()),
                BackendError::Invalid { .. }
            ),
            "{invalid:?}"
        );
    }
}

#[test]
fn a_cursor_names_the_registration_the_page_ended_with() {
    let reg_id = RegId::generate();

    assert_eq!(cursor_after(reg_id).unwrap().as_str(), reg_id.to_string());
}
