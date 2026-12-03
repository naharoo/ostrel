use crate::Location;
use crate::yaml::from_yaml_str;

config_enum! {
    /// A closed set used only to specify the macro.
    #[derive(Default)]
    enum Fruit {
        #[default]
        Apple = "apple",
        BloodOrange = "blood-orange",
    }
}

#[test]
fn every_value_is_listed_in_declaration_order() {
    assert_eq!(Fruit::ALL, [Fruit::Apple, Fruit::BloodOrange]);
}

#[test]
fn each_value_has_its_declared_name() {
    assert_eq!(Fruit::Apple.name(), "apple");
    assert_eq!(Fruit::BloodOrange.name(), "blood-orange");
}

#[test]
fn display_is_the_name() {
    assert_eq!(Fruit::BloodOrange.to_string(), "blood-orange");
}

#[test]
fn reads_each_value_by_its_name() {
    assert_eq!(from_yaml_str::<Fruit>("apple"), Ok(Fruit::Apple));
    assert_eq!(
        from_yaml_str::<Fruit>("blood-orange"),
        Ok(Fruit::BloodOrange)
    );
}

#[test]
fn keeps_other_derives_and_attributes() {
    assert_eq!(Fruit::default(), Fruit::Apple);
}

#[derive(Debug, serde::Deserialize)]
struct Basket {
    #[expect(dead_code, reason = "read only to locate its error")]
    fruit: Fruit,
}

#[test]
fn rejects_an_unknown_name_listing_the_accepted_ones() {
    let error = from_yaml_str::<Fruit>("pear").unwrap_err();
    assert_eq!(
        error.message(),
        "invalid value: string \"pear\", expected one of `apple`, `blood-orange`"
    );
}

#[test]
fn reports_an_unknown_name_at_its_key() {
    let error = from_yaml_str::<Basket>("\nfruit: pear\n").unwrap_err();
    assert_eq!(
        error.message(),
        "invalid value: string \"pear\", expected one of `apple`, `blood-orange`"
    );
    assert_eq!(error.location(), Some(Location { line: 2, column: 1 }));
}

#[test]
fn rejects_a_name_in_the_wrong_case() {
    let error = from_yaml_str::<Fruit>("Apple").unwrap_err();
    assert_eq!(
        error.message(),
        "invalid value: string \"Apple\", expected one of `apple`, `blood-orange`"
    );
}

#[test]
fn rejects_a_variant_spelled_as_in_rust() {
    let error = from_yaml_str::<Fruit>("BloodOrange").unwrap_err();
    assert_eq!(
        error.message(),
        "invalid value: string \"BloodOrange\", expected one of `apple`, `blood-orange`"
    );
}

#[test]
fn rejects_a_sequence() {
    let error = from_yaml_str::<Fruit>("[apple]").unwrap_err();
    assert_eq!(error.message(), "expected string scalar");
}
