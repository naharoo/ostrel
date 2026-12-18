use super::*;
use crate::RandomUnavailable;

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

#[test]
fn only_a_provider_that_could_not_be_reached_is_worth_asking_again() {
    let unreachable = ProviderError::Unavailable {
        reason: "throttled".to_owned(),
    };
    let refused = ProviderError::Refused {
        reason: "the key is disabled".to_owned(),
    };
    assert!(unreachable.is_transient());
    assert!(!refused.is_transient());
    assert_eq!(
        unreachable.to_string(),
        "the key provider is unavailable: throttled"
    );
    assert_eq!(
        refused.to_string(),
        "the key provider refused: the key is disabled"
    );
}

#[test]
fn every_failure_of_the_static_provider_is_final() {
    let finals = [
        ProviderError::UnknownMasterKey { id: "k".to_owned() },
        ProviderError::UnwrapFailed {
            dek_id: "d".to_owned(),
        },
        ProviderError::MalformedWrap {
            dek_id: "d".to_owned(),
        },
        ProviderError::WrongProvider {
            dek_id: "d".to_owned(),
            found: 2,
        },
        ProviderError::WrapFailed,
        ProviderError::Random(RandomUnavailable),
    ];
    for failure in finals {
        assert!(!failure.is_transient(), "{failure} is final");
    }
}
