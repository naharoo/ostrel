use proptest::prelude::*;
use uuid::Builder;

use super::*;

const V7_TEXT: &str = "0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const V4_TEXT: &str = "0192f8a4-7b3c-4d2e-9f10-1a2b3c4d5e6f";

fn v7_uuid() -> Uuid {
    Uuid::parse_str(V7_TEXT).unwrap()
}

#[test]
fn generate_produces_uuid_v7_with_kind_prefix() {
    let call_id = CallId::generate();
    let reg_id = RegId::generate();
    let node_id = NodeId::generate();
    let dek_id = DekId::generate();

    assert_eq!(call_id.as_uuid().get_version_num(), 7);
    assert!(call_id.to_string().starts_with("c_"));
    assert!(reg_id.to_string().starts_with("r_"));
    assert!(node_id.to_string().starts_with("n_"));
    assert!(dek_id.to_string().starts_with("d_"));
}

#[test]
fn generate_yields_distinct_ids() {
    assert_ne!(CallId::generate(), CallId::generate());
}

#[test]
fn display_is_prefix_and_lowercase_hyphenated_uuid() {
    let call_id = CallId::try_from(v7_uuid()).unwrap();

    assert_eq!(call_id.to_string(), format!("c_{V7_TEXT}"));
}

#[test]
fn parse_accepts_each_kind_with_its_own_prefix() {
    assert_eq!(
        format!("c_{V7_TEXT}").parse::<CallId>().unwrap().as_uuid(),
        v7_uuid()
    );
    assert_eq!(
        format!("r_{V7_TEXT}").parse::<RegId>().unwrap().as_uuid(),
        v7_uuid()
    );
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
        format!("r_{V7_TEXT}").parse::<CallId>(),
        Err(IdError::WrongPrefix { expected: "c_" })
    );
    assert_eq!(
        format!("c_{V7_TEXT}").parse::<RegId>(),
        Err(IdError::WrongPrefix { expected: "r_" })
    );
    assert_eq!(
        format!("d_{V7_TEXT}").parse::<NodeId>(),
        Err(IdError::WrongPrefix { expected: "n_" })
    );
    assert_eq!(
        format!("n_{V7_TEXT}").parse::<DekId>(),
        Err(IdError::WrongPrefix { expected: "d_" })
    );
}

#[test]
fn parse_rejects_missing_prefix() {
    assert_eq!(
        V7_TEXT.parse::<CallId>(),
        Err(IdError::WrongPrefix { expected: "c_" })
    );
}

#[test]
fn parse_rejects_uppercase_prefix() {
    assert_eq!(
        format!("C_{V7_TEXT}").parse::<CallId>(),
        Err(IdError::WrongPrefix { expected: "c_" })
    );
}

#[test]
fn parse_rejects_empty() {
    assert_eq!("".parse::<CallId>(), Err(IdError::Empty));
}

#[test]
fn parse_rejects_prefix_alone() {
    assert_eq!("c_".parse::<CallId>(), Err(IdError::MalformedUuid));
}

#[test]
fn parse_rejects_leading_whitespace() {
    assert_eq!(
        format!(" c_{V7_TEXT}").parse::<CallId>(),
        Err(IdError::ContainsWhitespace)
    );
}

#[test]
fn parse_rejects_trailing_whitespace() {
    assert_eq!(
        format!("c_{V7_TEXT}\n").parse::<CallId>(),
        Err(IdError::ContainsWhitespace)
    );
}

#[test]
fn parse_rejects_whitespace_only() {
    assert_eq!("   ".parse::<CallId>(), Err(IdError::ContainsWhitespace));
}

#[test]
fn parse_rejects_inner_whitespace() {
    assert_eq!(
        "c_ 0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".parse::<CallId>(),
        Err(IdError::ContainsWhitespace)
    );
}

#[test]
fn parse_rejects_uuid_version_4() {
    assert_eq!(
        format!("c_{V4_TEXT}").parse::<CallId>(),
        Err(IdError::WrongUuidVersion { found: 4 })
    );
}

#[test]
fn parse_rejects_nil_uuid() {
    assert_eq!(
        "c_00000000-0000-0000-0000-000000000000".parse::<CallId>(),
        Err(IdError::WrongUuidVersion { found: 0 })
    );
}

#[test]
fn parse_rejects_uuid_v7_with_non_rfc_variant() {
    assert_eq!(
        "c_0192f8a4-7b3c-7d2e-cf10-1a2b3c4d5e6f".parse::<CallId>(),
        Err(IdError::WrongUuidVariant)
    );
}

#[test]
fn parse_rejects_uppercase_uuid() {
    assert_eq!(
        "c_0192F8A4-7B3C-7D2E-9F10-1A2B3C4D5E6F".parse::<CallId>(),
        Err(IdError::MalformedUuid)
    );
}

#[test]
fn parse_rejects_uuid_without_hyphens() {
    assert_eq!(
        "c_0192f8a47b3c7d2e9f101a2b3c4d5e6f".parse::<CallId>(),
        Err(IdError::MalformedUuid)
    );
}

#[test]
fn parse_rejects_braced_uuid() {
    assert_eq!(
        format!("c_{{{V7_TEXT}}}").parse::<CallId>(),
        Err(IdError::MalformedUuid)
    );
}

#[test]
fn parse_rejects_urn_uuid() {
    assert_eq!(
        format!("c_urn:uuid:{V7_TEXT}").parse::<CallId>(),
        Err(IdError::MalformedUuid)
    );
}

#[test]
fn parse_rejects_misplaced_hyphen() {
    assert_eq!(
        "c_0192f8a47-b3c-7d2e-9f10-1a2b3c4d5e6f".parse::<CallId>(),
        Err(IdError::MalformedUuid)
    );
}

#[test]
fn parse_rejects_non_hex_digit() {
    assert_eq!(
        "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6g".parse::<CallId>(),
        Err(IdError::MalformedUuid)
    );
}

#[test]
fn parse_rejects_truncated_uuid() {
    assert_eq!(
        "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6".parse::<CallId>(),
        Err(IdError::MalformedUuid)
    );
}

#[test]
fn parse_rejects_trailing_characters() {
    assert_eq!(
        format!("c_{V7_TEXT}0").parse::<CallId>(),
        Err(IdError::MalformedUuid)
    );
}

#[test]
fn parse_rejects_non_ascii_after_prefix() {
    assert_eq!(
        "c_é192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6".parse::<CallId>(),
        Err(IdError::MalformedUuid)
    );
}

#[test]
fn try_from_str_matches_parse() {
    assert_eq!(
        CallId::try_from(format!("c_{V7_TEXT}").as_str()),
        format!("c_{V7_TEXT}").parse::<CallId>()
    );
}

#[test]
fn try_from_uuid_rejects_version_4() {
    let v4 = Uuid::parse_str(V4_TEXT).unwrap();

    assert_eq!(
        CallId::try_from(v4),
        Err(IdError::WrongUuidVersion { found: 4 })
    );
}

#[test]
fn try_from_uuid_rejects_non_rfc_variant() {
    let microsoft_variant = Uuid::parse_str("0192f8a4-7b3c-7d2e-cf10-1a2b3c4d5e6f").unwrap();

    assert_eq!(
        CallId::try_from(microsoft_variant),
        Err(IdError::WrongUuidVariant)
    );
}

#[test]
fn ids_order_by_uuid_creation_time() {
    let earlier =
        CallId::try_from(Builder::from_unix_timestamp_millis(1_000, &[0; 10]).into_uuid()).unwrap();
    let later =
        CallId::try_from(Builder::from_unix_timestamp_millis(2_000, &[0; 10]).into_uuid()).unwrap();

    assert!(earlier < later);
}

#[test]
fn debug_names_the_kind_and_shows_the_text_form() {
    let call_id = CallId::try_from(v7_uuid()).unwrap();

    assert_eq!(format!("{call_id:?}"), format!("CallId(\"c_{V7_TEXT}\")"));
}

fn any_v7_uuid() -> impl Strategy<Value = Uuid> {
    (0..=0xFFFF_FFFF_FFFF_u64, any::<[u8; 10]>()).prop_map(|(millis, random)| {
        Builder::from_unix_timestamp_millis(millis, &random).into_uuid()
    })
}

proptest! {
    #[test]
    fn call_id_parse_of_display_is_identity(uuid in any_v7_uuid()) {
        let call_id = CallId::try_from(uuid).unwrap();

        prop_assert_eq!(call_id.to_string().parse::<CallId>(), Ok(call_id));
    }

    #[test]
    fn reg_id_parse_of_display_is_identity(uuid in any_v7_uuid()) {
        let reg_id = RegId::try_from(uuid).unwrap();

        prop_assert_eq!(reg_id.to_string().parse::<RegId>(), Ok(reg_id));
    }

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

    #[test]
    fn display_of_parse_is_identity_for_canonical_text(uuid in any_v7_uuid()) {
        let text = format!("c_{uuid}");

        prop_assert_eq!(text.parse::<CallId>().map(|call_id| call_id.to_string()), Ok(text));
    }

    #[test]
    fn parse_never_accepts_a_non_v7_uuid(bytes in any::<[u8; 16]>()) {
        let uuid = Uuid::from_bytes(bytes);
        prop_assume!(uuid.get_version_num() != 7);

        prop_assert_eq!(
            format!("c_{uuid}").parse::<CallId>(),
            Err(IdError::WrongUuidVersion { found: uuid.get_version_num() })
        );
    }
}
