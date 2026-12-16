use super::*;

#[test]
fn every_refusal_names_what_it_is_about_in_its_message() {
    assert_eq!(
        ProviderError::UnknownMasterKey {
            id: "pk-1".to_owned()
        }
        .to_string(),
        "the master key pk-1 is not held"
    );
    assert_eq!(
        ProviderError::UnwrapFailed {
            dek_id: "d_1".to_owned()
        }
        .to_string(),
        "the wrapped DEK d_1 does not unwrap"
    );
}
