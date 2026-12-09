use ostrel_proto::identifiers::RegId;

use super::*;
use crate::state::test_support::{create, group, op};

fn positions() -> Positions {
    Positions(BTreeMap::from([
        ((create(), Place::Group(group("blue"))), Position::After(7)),
        ((create(), Place::Unassigned), Position::Ended),
        (
            (op("acme.orders.v1.Orders/Ship"), Place::Unassigned),
            Position::After(u64::MAX),
        ),
    ]))
}

fn text(reg_id: &RegId, rest: &str) -> ClaimContinuation {
    ClaimContinuation::try_from(format!("{reg_id}{rest}")).unwrap()
}

#[test]
fn a_continuation_decodes_to_the_positions_it_was_encoded_from() {
    let reg_id = RegId::generate();

    let decoded = decode(&encode(&reg_id, &positions()), &reg_id);

    assert_eq!(decoded, Ok(positions()));
}

#[test]
fn a_continuation_without_positions_decodes_to_none() {
    let reg_id = RegId::generate();

    assert_eq!(
        decode(&encode(&reg_id, &Positions::default()), &reg_id),
        Ok(Positions::default())
    );
}

#[test]
fn a_continuation_handed_out_for_another_registration_is_refused() {
    let handed_out = RegId::generate();
    let claiming = RegId::generate();
    let continuation = encode(&handed_out, &positions());

    assert_eq!(
        decode(&continuation, &claiming),
        Err(ContinuationError {
            text: continuation.to_string(),
            reg_id: claiming,
        })
    );
}

#[test]
fn a_continuation_that_is_not_the_text_this_backend_writes_is_refused() {
    let reg_id = RegId::generate();
    let hex_op = hex("acme.orders.v1.Orders/Create");
    let garbled = [
        ClaimContinuation::try_from("garbled").unwrap(),
        text(&reg_id, ";"),
        text(&reg_id, &format!(";{hex_op}")),
        text(&reg_id, &format!(";{hex_op},u")),
        text(&reg_id, &format!(";{hex_op},u,")),
        text(&reg_id, &format!(";{hex_op},u,minus")),
        text(&reg_id, &format!(";{hex_op},u,-1")),
        text(&reg_id, &format!(";{hex_op},x,3")),
        text(&reg_id, &format!(";{hex_op},g,3")),
        text(&reg_id, &format!(";{hex_op},gzz,3")),
        text(&reg_id, &format!(";{hex_op},g{},3,4", hex("blue"))),
        text(&reg_id, &format!(";nothex,u,3")),
        text(&reg_id, &format!(";{},u,3", hex("not an op"))),
        text(&reg_id, &format!(";{hex_op},u,3;{hex_op},u,4")),
    ];

    for continuation in garbled {
        assert_eq!(
            decode(&continuation, &reg_id),
            Err(ContinuationError {
                text: continuation.to_string(),
                reg_id,
            }),
            "{continuation}"
        );
    }
}
