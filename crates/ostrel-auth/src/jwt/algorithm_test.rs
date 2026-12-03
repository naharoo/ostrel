use ostrel_config::SigningAlgorithm;

use super::*;

#[test]
fn from_header_accepts_every_supported_algorithm_by_its_jws_name() {
    let supported = [
        ("RS256", JwsAlgorithm::Rs256),
        ("RS384", JwsAlgorithm::Rs384),
        ("RS512", JwsAlgorithm::Rs512),
        ("PS256", JwsAlgorithm::Ps256),
        ("PS384", JwsAlgorithm::Ps384),
        ("PS512", JwsAlgorithm::Ps512),
        ("ES256", JwsAlgorithm::Es256),
        ("ES384", JwsAlgorithm::Es384),
        ("EdDSA", JwsAlgorithm::EdDsa),
    ];
    for (name, algorithm) in supported {
        assert_eq!(JwsAlgorithm::from_header(name), Ok(algorithm));
        assert_eq!(algorithm.name(), name);
    }
}

#[test]
fn from_header_rejects_none_in_any_letter_case() {
    for name in ["none", "None", "NONE", "nOnE"] {
        assert_eq!(JwsAlgorithm::from_header(name), Err(AlgorithmError::None));
    }
}

#[test]
fn from_header_rejects_every_hmac_algorithm() {
    for name in ["HS256", "HS384", "HS512"] {
        assert_eq!(
            JwsAlgorithm::from_header(name),
            Err(AlgorithmError::Hmac {
                name: name.to_owned()
            })
        );
    }
}

#[test]
fn from_header_rejects_unknown_algorithms_and_wrong_letter_case() {
    for name in ["ES512", "RSA-OAEP", "", "rs256", "eddsa", "Ed25519"] {
        assert_eq!(
            JwsAlgorithm::from_header(name),
            Err(AlgorithmError::Unsupported {
                name: name.to_owned()
            })
        );
    }
}

#[test]
fn every_configurable_algorithm_maps_to_the_jws_algorithm_of_the_same_name() {
    let configurable = [
        (SigningAlgorithm::Rs256, "RS256"),
        (SigningAlgorithm::Rs384, "RS384"),
        (SigningAlgorithm::Rs512, "RS512"),
        (SigningAlgorithm::Ps256, "PS256"),
        (SigningAlgorithm::Ps384, "PS384"),
        (SigningAlgorithm::Ps512, "PS512"),
        (SigningAlgorithm::Es256, "ES256"),
        (SigningAlgorithm::Es384, "ES384"),
        (SigningAlgorithm::EdDsa, "EdDSA"),
    ];
    for (configured, name) in configurable {
        assert_eq!(JwsAlgorithm::from(configured).name(), name);
    }
}

#[test]
fn default_accepted_algorithms_are_rs256_ps256_es256_and_eddsa() {
    assert_eq!(
        DEFAULT_ACCEPTED_ALGORITHMS,
        [
            JwsAlgorithm::Rs256,
            JwsAlgorithm::Ps256,
            JwsAlgorithm::Es256,
            JwsAlgorithm::EdDsa
        ]
    );
}
