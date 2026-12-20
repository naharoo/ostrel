use proptest::prelude::*;

use super::*;

fn package(text: &str) -> Result<ContractPackage, ContractPackageError> {
    text.parse()
}

fn op_id(text: &str) -> Result<OpId, OpIdError> {
    text.parse()
}

#[test]
fn package_accepts_stable_major_version() {
    assert_eq!(
        package("acme.orders.v1").unwrap().as_str(),
        "acme.orders.v1"
    );
}

#[test]
fn package_accepts_multi_digit_major_version() {
    assert_eq!(
        package("acme.orders.v10").unwrap().as_str(),
        "acme.orders.v10"
    );
}

#[test]
fn package_accepts_beta_major_version() {
    assert_eq!(
        package("acme.orders.v2beta1").unwrap().as_str(),
        "acme.orders.v2beta1"
    );
}

#[test]
fn package_accepts_alpha_major_version() {
    assert_eq!(
        package("acme.orders.v3alpha12").unwrap().as_str(),
        "acme.orders.v3alpha12"
    );
}

#[test]
fn package_accepts_version_segment_alone() {
    assert_eq!(package("v1").unwrap().as_str(), "v1");
}

#[test]
fn package_accepts_underscores_and_mixed_case_segments() {
    assert_eq!(
        package("Acme_Corp._internal.v1").unwrap().as_str(),
        "Acme_Corp._internal.v1"
    );
}

#[test]
fn package_rejects_empty() {
    assert_eq!(package(""), Err(ContractPackageError::Empty));
}

#[test]
fn package_rejects_version_zero() {
    assert_eq!(package("acme.orders.v0"), Err(missing_major_version("v0")));
}

#[test]
fn package_rejects_version_with_leading_zero() {
    assert_eq!(
        package("acme.orders.v01"),
        Err(missing_major_version("v01"))
    );
}

#[test]
fn package_rejects_pre_release_without_major_version() {
    assert_eq!(
        package("acme.orders.beta"),
        Err(missing_major_version("beta"))
    );
}

#[test]
fn package_rejects_pre_release_without_number() {
    assert_eq!(
        package("acme.orders.v2beta"),
        Err(missing_major_version("v2beta"))
    );
}

#[test]
fn package_rejects_pre_release_number_zero() {
    assert_eq!(
        package("acme.orders.v2beta0"),
        Err(missing_major_version("v2beta0"))
    );
}

#[test]
fn package_rejects_pre_release_number_with_leading_zero() {
    assert_eq!(
        package("acme.orders.v2beta01"),
        Err(missing_major_version("v2beta01"))
    );
}

#[test]
fn package_rejects_unknown_pre_release_label() {
    assert_eq!(
        package("acme.orders.v2rc1"),
        Err(missing_major_version("v2rc1"))
    );
}

#[test]
fn package_rejects_uppercase_version_prefix() {
    assert_eq!(package("acme.orders.V1"), Err(missing_major_version("V1")));
}

#[test]
fn package_rejects_uppercase_pre_release_label() {
    assert_eq!(
        package("acme.orders.v2Beta1"),
        Err(missing_major_version("v2Beta1"))
    );
}

#[test]
fn package_rejects_bare_v() {
    assert_eq!(package("acme.orders.v"), Err(missing_major_version("v")));
}

#[test]
fn package_rejects_version_not_in_last_segment() {
    assert_eq!(
        package("acme.v1.orders"),
        Err(missing_major_version("orders"))
    );
}

#[test]
fn package_rejects_leading_dot() {
    assert_eq!(package(".acme.v1"), Err(invalid_segment("")));
}

#[test]
fn package_rejects_trailing_dot() {
    assert_eq!(package("acme.v1."), Err(invalid_segment("")));
}

#[test]
fn package_rejects_consecutive_dots() {
    assert_eq!(package("acme..v1"), Err(invalid_segment("")));
}

#[test]
fn package_rejects_segment_starting_with_digit() {
    assert_eq!(package("acme.9orders.v1"), Err(invalid_segment("9orders")));
}

#[test]
fn package_rejects_segment_with_hyphen() {
    assert_eq!(package("acme-corp.v1"), Err(invalid_segment("acme-corp")));
}

#[test]
fn package_rejects_whitespace() {
    assert_eq!(package(" acme.v1"), Err(invalid_segment(" acme")));
}

#[test]
fn package_rejects_non_ascii_letter() {
    assert_eq!(package("acmé.v1"), Err(invalid_segment("acmé")));
}

#[test]
fn op_id_parses_package_service_and_method() {
    let op = op_id("acme.orders.v1.Orders/Create").unwrap();

    assert_eq!(op.package().as_str(), "acme.orders.v1");
    assert_eq!(op.service(), "Orders");
    assert_eq!(op.method(), "Create");
}

#[test]
fn op_id_displays_as_parsed() {
    assert_eq!(
        op_id("acme.orders.v2beta1.Orders/Create")
            .unwrap()
            .to_string(),
        "acme.orders.v2beta1.Orders/Create"
    );
}

#[test]
fn op_id_is_case_sensitive() {
    let upper = op_id("acme.orders.v1.Orders/Create").unwrap();
    let lower = op_id("acme.orders.v1.orders/create").unwrap();

    assert_ne!(upper, lower);
    assert_eq!(lower.to_string(), "acme.orders.v1.orders/create");
}

#[test]
fn op_id_rejects_empty() {
    assert_eq!(op_id(""), Err(OpIdError::Empty));
}

#[test]
fn op_id_rejects_missing_method_separator() {
    assert_eq!(
        op_id("acme.orders.v1.Orders.Create"),
        Err(OpIdError::MissingMethodSeparator)
    );
}

#[test]
fn op_id_rejects_missing_method() {
    assert_eq!(
        op_id("acme.orders.v1.Orders/"),
        Err(OpIdError::MissingMethod)
    );
}

#[test]
fn op_id_rejects_missing_service() {
    assert_eq!(
        op_id("acme.orders.v1./Create"),
        Err(OpIdError::MissingService)
    );
}

#[test]
fn op_id_rejects_missing_package() {
    assert_eq!(op_id("Orders/Create"), Err(OpIdError::MissingPackage));
}

#[test]
fn op_id_rejects_empty_package() {
    assert_eq!(op_id(".Orders/Create"), Err(OpIdError::MissingPackage));
}

#[test]
fn op_id_rejects_missing_everything_but_separator() {
    assert_eq!(op_id("/"), Err(OpIdError::MissingMethod));
}

#[test]
fn op_id_rejects_package_without_major_version() {
    assert_eq!(
        op_id("acme.orders.Orders/Create"),
        Err(OpIdError::InvalidPackage(missing_major_version("orders")))
    );
}

#[test]
fn op_id_rejects_service_in_place_of_version() {
    assert_eq!(
        op_id("acme.v1/Create"),
        Err(OpIdError::InvalidPackage(missing_major_version("acme")))
    );
}

#[test]
fn op_id_rejects_second_method_separator() {
    assert_eq!(
        op_id("acme.orders.v1.Orders/Create/Now"),
        Err(OpIdError::InvalidMethod {
            method: "Create/Now".to_owned()
        })
    );
}

#[test]
fn op_id_rejects_method_with_dot() {
    assert_eq!(
        op_id("acme.orders.v1.Orders/Create.Now"),
        Err(OpIdError::InvalidMethod {
            method: "Create.Now".to_owned()
        })
    );
}

#[test]
fn op_id_rejects_method_starting_with_digit() {
    assert_eq!(
        op_id("acme.orders.v1.Orders/1Create"),
        Err(OpIdError::InvalidMethod {
            method: "1Create".to_owned()
        })
    );
}

#[test]
fn op_id_rejects_service_with_hyphen() {
    assert_eq!(
        op_id("acme.orders.v1.Order-Service/Create"),
        Err(OpIdError::InvalidService {
            service: "Order-Service".to_owned()
        })
    );
}

#[test]
fn op_id_rejects_leading_whitespace() {
    assert_eq!(
        op_id(" acme.orders.v1.Orders/Create"),
        Err(OpIdError::InvalidPackage(invalid_segment(" acme")))
    );
}

#[test]
fn op_id_rejects_trailing_whitespace() {
    assert_eq!(
        op_id("acme.orders.v1.Orders/Create "),
        Err(OpIdError::InvalidMethod {
            method: "Create ".to_owned()
        })
    );
}

fn missing_major_version(last_segment: &str) -> ContractPackageError {
    ContractPackageError::MissingMajorVersion {
        last_segment: last_segment.to_owned(),
    }
}

fn invalid_segment(segment: &str) -> ContractPackageError {
    ContractPackageError::InvalidSegment {
        segment: segment.to_owned(),
    }
}

const IDENTIFIER: &str = "[A-Za-z_][A-Za-z0-9_]{0,10}";
const MAJOR_VERSION: &str = "v[1-9][0-9]{0,3}((alpha|beta)[1-9][0-9]{0,3})?";

fn any_package_text() -> impl Strategy<Value = String> {
    (prop::collection::vec(IDENTIFIER, 0..4), MAJOR_VERSION).prop_map(|(mut segments, version)| {
        segments.push(version);
        segments.join(".")
    })
}

fn any_op_id_text() -> impl Strategy<Value = String> {
    (any_package_text(), IDENTIFIER, IDENTIFIER)
        .prop_map(|(package, service, method)| format!("{package}.{service}/{method}"))
}

#[test]
fn package_try_from_str_accepts_what_parse_accepts() {
    assert_eq!(
        ContractPackage::try_from("acme.orders.v1"),
        package("acme.orders.v1")
    );
}

#[test]
fn package_try_from_str_rejects_what_parse_rejects() {
    assert_eq!(
        ContractPackage::try_from("acme.orders"),
        Err(ContractPackageError::MissingMajorVersion {
            last_segment: "orders".to_owned()
        })
    );
}

#[test]
fn op_id_try_from_str_accepts_what_parse_accepts() {
    assert_eq!(
        OpId::try_from("acme.orders.v1.Orders/Create"),
        op_id("acme.orders.v1.Orders/Create")
    );
}

#[test]
fn op_id_try_from_str_rejects_what_parse_rejects() {
    assert_eq!(
        OpId::try_from("acme.orders.v1.Orders"),
        Err(OpIdError::MissingMethodSeparator)
    );
}

proptest! {
    #[test]
    fn package_display_of_parse_is_identity(text in any_package_text()) {
        prop_assert_eq!(package(&text).map(|package| package.to_string()), Ok(text));
    }

    #[test]
    fn package_parse_of_display_is_identity(text in any_package_text()) {
        let parsed = package(&text).unwrap();

        prop_assert_eq!(package(&parsed.to_string()), Ok(parsed));
    }

    #[test]
    fn op_id_display_of_parse_is_identity(text in any_op_id_text()) {
        prop_assert_eq!(op_id(&text).map(|op| op.to_string()), Ok(text));
    }

    #[test]
    fn op_id_parse_of_display_is_identity(text in any_op_id_text()) {
        let parsed = op_id(&text).unwrap();

        prop_assert_eq!(op_id(&parsed.to_string()), Ok(parsed));
    }
}
