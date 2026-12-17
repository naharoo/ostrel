use proptest::prelude::*;

use crate::canonical_descriptor_set::{ContentHash, ContentHashLiteral};
use crate::detail_code;
use crate::identifiers::{OpId, OpIdLiteral};

const DIGEST: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

const ACCEPTED_OP_IDS: [&str; 7] = [
    "acme.orders.v1.Orders/Create",
    "a.v1.S/M",
    "acme.orders.v2beta1.Orders/Create",
    "acme.orders.v10alpha3.Orders/Create",
    "_a._b.v1._S/_m",
    "acme.orders.v1.Orders/Create_2",
    "acme.v1.v1.Orders/Create",
];

const REFUSED_OP_IDS: [&str; 24] = [
    "",
    "acme.orders.v1.Orders",
    "acme.orders.v1.Orders/",
    "Orders/Create",
    ".Orders/Create",
    "acme.orders.v1./Create",
    "acme.orders.v1.Orders/Create/More",
    "acme.orders.v1.Orders/1Create",
    "acme.orders.v1.1Orders/Create",
    "acme.orders.v1.Ord-ers/Create",
    "acme.orders.v1.Orders/Cre ate",
    "acme.orders.Orders/Create",
    "acme.orders.v0.Orders/Create",
    "acme.orders.v01.Orders/Create",
    "acme.orders.v1alpha.Orders/Create",
    "acme.orders.v1beta.Orders/Create",
    "acme.orders.v1beta0.Orders/Create",
    "acme.orders.v1alpha0.Orders/Create",
    "acme.orders.v1gamma1.Orders/Create",
    "acme..v1.Orders/Create",
    "acme.1orders.v1.Orders/Create",
    "acme.orders.v1.Ordérs/Create",
    "acme.orders.v1.Orders/Créate",
    " acme.orders.v1.Orders/Create",
];

fn digest_with(prefix: &str, digest: &str) -> String {
    format!("{prefix}{digest}")
}

#[test]
fn op_id_macro_builds_the_op_id_its_text_parses_to() {
    let built: OpId = op_id!("acme.orders.v1.Orders/Create");

    assert_eq!(Ok(built), "acme.orders.v1.Orders/Create".parse::<OpId>());
}

#[test]
fn op_id_macro_is_usable_in_a_const_context() {
    const LITERAL: OpIdLiteral<'static> = op_id!(literal "acme.orders.v1.Orders/Create");

    assert_eq!(
        OpId::from(LITERAL).to_string(),
        "acme.orders.v1.Orders/Create"
    );
}

#[test]
fn op_id_literal_accepts_each_valid_text_and_agrees_with_the_parser() {
    for text in ACCEPTED_OP_IDS {
        let literal = OpIdLiteral::of(text).unwrap_or_else(|| panic!("{text} is accepted"));

        assert_eq!(Ok(OpId::from(literal)), text.parse::<OpId>(), "{text}");
    }
}

#[test]
fn op_id_literal_refuses_each_invalid_text_the_parser_refuses() {
    for text in REFUSED_OP_IDS {
        assert!(OpIdLiteral::of(text).is_none(), "{text:?}");
        assert!(text.parse::<OpId>().is_err(), "{text:?}");
    }
}

#[test]
fn content_hash_macro_builds_the_hash_its_text_parses_to() {
    let built: ContentHash =
        content_hash!("sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");

    assert_eq!(
        Ok(built),
        digest_with("sha256:", DIGEST).parse::<ContentHash>()
    );
}

#[test]
fn content_hash_macro_is_usable_in_a_const_context() {
    const LITERAL: ContentHashLiteral<'static> = content_hash!(literal "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");

    assert_eq!(
        ContentHash::from(LITERAL).as_str(),
        digest_with("sha256:", DIGEST)
    );
}

#[test]
fn content_hash_literal_refuses_what_the_parser_refuses() {
    let upper = DIGEST.to_uppercase();
    let non_hex = format!("g{}", DIGEST.chars().skip(1).collect::<String>());
    let short: String = DIGEST.chars().take(63).collect();
    let long = digest_with(DIGEST, "0");
    let cases = [
        String::new(),
        "sha256:".to_owned(),
        digest_with("", DIGEST),
        digest_with("sha512:", DIGEST),
        digest_with("SHA256:", DIGEST),
        digest_with("sha256:", &short),
        digest_with("sha256:", &long),
        digest_with("sha256:", &upper),
        digest_with("sha256:", &non_hex),
        digest_with("sha256:", "é"),
    ];

    for text in &cases {
        assert!(ContentHashLiteral::of(text).is_none(), "{text:?}");
        assert!(text.parse::<ContentHash>().is_err(), "{text:?}");
    }
}

#[test]
fn content_hash_literal_accepts_exactly_sixty_four_lowercase_hex_digits() {
    let text = digest_with("sha256:", DIGEST);

    let literal = ContentHashLiteral::of(&text).expect("a valid hash is accepted");

    assert_eq!(ContentHash::from(literal).as_str(), text);
}

const MUTATION_CHARACTERS: [char; 12] =
    ['/', '.', '0', '1', '9', 'A', 'z', '_', '-', ' ', 'é', ':'];

#[derive(Debug, Clone, Copy)]
enum Mutation {
    Drop,
    Insert,
    Replace,
    Truncate,
    Extend,
}

fn valid_op_id() -> impl Strategy<Value = String> {
    let identifier = "[a-zA-Z_][a-zA-Z0-9_]{0,6}";
    let version = (
        1..1000_u32,
        prop::option::of((prop::sample::select(vec!["alpha", "beta"]), 1..100_u32)),
    )
        .prop_map(|(major, pre_release)| match pre_release {
            Some((kind, number)) => format!("v{major}{kind}{number}"),
            None => format!("v{major}"),
        });
    (
        prop::collection::vec(identifier, 0..3),
        version,
        identifier,
        identifier,
    )
        .prop_map(|(mut package, version, service, method)| {
            package.push(version);
            format!("{}.{service}/{method}", package.join("."))
        })
}

fn valid_content_hash() -> impl Strategy<Value = String> {
    "[0-9a-f]{64}".prop_map(|digest| digest_with("sha256:", &digest))
}

fn mutated(valid: impl Strategy<Value = String>) -> impl Strategy<Value = String> {
    (
        valid,
        prop::sample::select(vec![
            Mutation::Drop,
            Mutation::Insert,
            Mutation::Replace,
            Mutation::Truncate,
            Mutation::Extend,
        ]),
        any::<prop::sample::Index>(),
        prop::sample::select(MUTATION_CHARACTERS.to_vec()),
    )
        .prop_map(|(text, mutation, position, character)| {
            let mut characters: Vec<char> = text.chars().collect();
            let at = position.index(characters.len());
            match mutation {
                Mutation::Drop => {
                    characters.remove(at);
                }
                Mutation::Insert => characters.insert(at, character),
                Mutation::Replace => characters[at] = character,
                Mutation::Truncate => characters.truncate(at),
                Mutation::Extend => characters.extend(std::iter::repeat_n(character, 64)),
            }
            characters.into_iter().collect()
        })
}

fn op_id_validators_agree(text: &str) -> Result<(), TestCaseError> {
    let literal = OpIdLiteral::of(text).map(OpId::from);

    prop_assert_eq!(literal, text.parse::<OpId>().ok());
    Ok(())
}

fn content_hash_validators_agree(text: &str) -> Result<(), TestCaseError> {
    let literal = ContentHashLiteral::of(text).map(ContentHash::from);

    prop_assert_eq!(literal, text.parse::<ContentHash>().ok());
    Ok(())
}

proptest! {
    #[test]
    fn op_id_literal_accepts_exactly_what_the_parser_accepts(text in "[a-zA-Z0-9_./é]{0,24}") {
        op_id_validators_agree(&text)?;
    }

    #[test]
    fn content_hash_literal_accepts_exactly_what_the_parser_accepts(
        text in "(sha256:)?[0-9a-fA-Fg]{0,66}"
    ) {
        content_hash_validators_agree(&text)?;
    }

    #[test]
    fn both_validators_accept_every_op_id_the_grammar_builds(text in valid_op_id()) {
        prop_assert!(OpIdLiteral::of(&text).is_some(), "{text:?}");
        prop_assert!(text.parse::<OpId>().is_ok(), "{text:?}");
    }

    #[test]
    fn both_validators_agree_on_a_valid_op_id_changed_by_one_edit(text in mutated(valid_op_id())) {
        op_id_validators_agree(&text)?;
    }

    #[test]
    fn both_validators_accept_every_content_hash_the_grammar_builds(text in valid_content_hash()) {
        prop_assert!(ContentHashLiteral::of(&text).is_some(), "{text:?}");
        prop_assert!(text.parse::<ContentHash>().is_ok(), "{text:?}");
    }

    #[test]
    fn both_validators_agree_on_a_valid_content_hash_changed_by_one_edit(
        text in mutated(valid_content_hash())
    ) {
        content_hash_validators_agree(&text)?;
    }
}

#[test]
fn the_detail_codes_a_node_and_an_sdk_name_are_spelled_once_here() {
    assert_eq!(detail_code::INVALID_RESPONSE, "INVALID_RESPONSE");
    assert_eq!(detail_code::UNDECLARED_ERROR, "UNDECLARED_ERROR");
    assert_eq!(
        detail_code::USER_ATTRIBUTE_NOT_REPRESENTABLE,
        "USER_ATTRIBUTE_NOT_REPRESENTABLE"
    );
}

#[test]
fn the_detail_codes_of_the_http_edge_are_spelled_once_here() {
    assert_eq!(detail_code::PATTERN_UNSUPPORTED, "PATTERN_UNSUPPORTED");
    assert_eq!(detail_code::PAYLOAD_TOO_LARGE, "PAYLOAD_TOO_LARGE");
    assert_eq!(detail_code::SEQ_GAP, "SEQ_GAP");
    assert_eq!(
        detail_code::CONTENT_TYPE_UNSUPPORTED,
        "CONTENT_TYPE_UNSUPPORTED"
    );
    assert_eq!(detail_code::ACCEPT_UNSUPPORTED, "ACCEPT_UNSUPPORTED");
    assert_eq!(detail_code::METHOD_NOT_ALLOWED, "METHOD_NOT_ALLOWED");
}
