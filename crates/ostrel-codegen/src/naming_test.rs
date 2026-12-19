use ostrel_proto::identifiers::OpId;

use super::*;
use crate::contract::MessageType;
use crate::parameters::Language;

const KEYWORDS: &[&str] = &["class", "default"];
const RESERVED: &[&str] = &["Client"];

fn scope() -> Scope {
    Scope::new(Language::Java, KEYWORDS, RESERVED)
}

fn op(text: &str) -> OpId {
    text.parse().expect("the test OpId is valid")
}

#[test]
fn two_elements_that_generate_one_item_are_refused_with_both_named() {
    let mut scope = scope();
    scope
        .claim("create", "acme.orders.v1.Orders/Create")
        .expect("the first claim holds");

    let error = scope
        .claim("create", "acme.orders.v1.Orders/CREATE")
        .expect_err("the second claim clashes");

    assert_eq!(
        error.to_string(),
        "`acme.orders.v1.Orders/Create` and `acme.orders.v1.Orders/CREATE` both generate the Java item `create`"
    );
}

#[test]
fn a_keyword_is_refused_as_the_identifier_an_element_generates() {
    let error = scope()
        .claim("class", "acme.orders.v1.Orders/Class")
        .expect_err("a keyword is refused");

    assert_eq!(
        error.to_string(),
        "`acme.orders.v1.Orders/Class` generates the Java identifier `class`, which is a keyword of Java"
    );
}

#[test]
fn a_name_the_stub_already_uses_is_refused() {
    let error = scope()
        .claim("Client", "acme.orders.v1.Client")
        .expect_err("a reserved name is refused");

    assert_eq!(
        error.to_string(),
        "`acme.orders.v1.Client` generates the Java item `Client`, which every stub of this plugin already uses"
    );
}

#[test]
fn a_keyword_is_refused_before_a_clash_and_a_reserved_name_before_both() {
    let mut scope = Scope::new(Language::Python, &["def"], &["def", "Ostrel"]);

    assert_eq!(
        scope.claim("def", "a").expect_err("refused"),
        NameError::Keyword {
            language: Language::Python,
            name: "def".to_owned(),
            element: "a".to_owned()
        }
    );
    assert_eq!(
        scope.claim("Ostrel", "b").expect_err("refused"),
        NameError::Reserved {
            language: Language::Python,
            name: "Ostrel".to_owned(),
            element: "b".to_owned()
        }
    );
}

#[test]
fn a_name_differing_in_case_is_another_name() {
    let mut scope = scope();
    scope.claim("create", "a").expect("the first claim holds");

    scope.claim("Create", "b").expect("another name is free");
}

#[test]
fn every_language_names_itself_as_its_people_do() {
    for (language, name) in [
        (Language::Rust, "Rust"),
        (Language::Java, "Java"),
        (Language::TypeScript, "TypeScript"),
        (Language::Python, "Python"),
    ] {
        assert_eq!(language.display_name(), name);
    }
}

fn message(full_name: &str) -> MessageType {
    MessageType::named(full_name, "acme.orders.v1", "acme/orders/v1/orders.proto")
}

#[test]
fn two_declared_errors_that_become_one_variant_are_refused() {
    let declared = [
        message("acme.orders.v1.Outer.Failed"),
        message("acme.orders.v1.Failed"),
    ];

    let error = check_variants(Language::Java, &op("acme.orders.v1.Orders/Create"), &declared, |m| {
        m.nesting().last().cloned().unwrap_or_default()
    })
    .expect_err("the variants clash");

    assert_eq!(
        error.to_string(),
        "`acme.orders.v1.Orders/Create` declares `acme.orders.v1.Outer.Failed` and `acme.orders.v1.Failed`, which both become the variant `Failed`"
    );
}

#[test]
fn declared_errors_with_distinct_variants_are_accepted() {
    let declared = [message("acme.orders.v1.A"), message("acme.orders.v1.B")];

    assert_eq!(
        check_variants(Language::Java, &op("acme.orders.v1.Orders/Create"), &declared, |m| {
            m.nesting().last().cloned().unwrap_or_default()
        }),
        Ok(())
    );
}
