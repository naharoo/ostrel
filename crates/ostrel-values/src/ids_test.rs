use ostrel_gateway_proto::identifiers::{CallId, IdError, RegId};
use proptest::prelude::*;
use uuid::{Builder, Uuid};

use super::*;

const V7_TEXT: &str = "0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn v7_uuid() -> Uuid {
    Uuid::parse_str(V7_TEXT).unwrap()
}

#[test]
fn generate_produces_uuid_v7_with_kind_prefix() {
    let node_id = NodeId::generate();
    let dek_id = DekId::generate();

    assert_eq!(node_id.as_uuid().get_version_num(), 7);
    assert!(node_id.to_string().starts_with("n_"));
    assert!(dek_id.to_string().starts_with("d_"));
}

#[test]
fn parse_accepts_each_kind_with_its_own_prefix() {
    assert_eq!(
        format!("n_{V7_TEXT}").parse::<NodeId>().unwrap().as_uuid(),
        v7_uuid()
    );
    assert_eq!(
        format!("d_{V7_TEXT}").parse::<DekId>().unwrap().as_uuid(),
        v7_uuid()
    );
}

#[test]
fn parse_rejects_prefix_of_another_kind() {
    assert_eq!(
        format!("d_{V7_TEXT}").parse::<NodeId>(),
        Err(IdError::WrongPrefix { expected: "n_" })
    );
    assert_eq!(
        format!("n_{V7_TEXT}").parse::<DekId>(),
        Err(IdError::WrongPrefix { expected: "d_" })
    );
    assert_eq!(
        format!("c_{V7_TEXT}").parse::<NodeId>(),
        Err(IdError::WrongPrefix { expected: "n_" })
    );
    assert_eq!(
        format!("n_{V7_TEXT}").parse::<CallId>(),
        Err(IdError::WrongPrefix { expected: "c_" })
    );
    assert_eq!(
        format!("d_{V7_TEXT}").parse::<RegId>(),
        Err(IdError::WrongPrefix { expected: "r_" })
    );
}

fn any_v7_uuid() -> impl Strategy<Value = Uuid> {
    (0..=0xFFFF_FFFF_FFFF_u64, any::<[u8; 10]>()).prop_map(|(millis, random)| {
        Builder::from_unix_timestamp_millis(millis, &random).into_uuid()
    })
}

proptest! {
    #[test]
    fn node_id_parse_of_display_is_identity(uuid in any_v7_uuid()) {
        let node_id = NodeId::try_from(uuid).unwrap();

        prop_assert_eq!(node_id.to_string().parse::<NodeId>(), Ok(node_id));
    }

    #[test]
    fn dek_id_parse_of_display_is_identity(uuid in any_v7_uuid()) {
        let dek_id = DekId::try_from(uuid).unwrap();

        prop_assert_eq!(dek_id.to_string().parse::<DekId>(), Ok(dek_id));
    }
}
