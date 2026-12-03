use super::*;
use crate::test_support::{FAILING_RANDOM, cheap_hash};

fn secret(text: &str) -> ClientSecret {
    ClientSecret::new(text.to_owned())
}

#[test]
fn hash_client_secret_writes_an_argon2id_phc_string_with_the_default_parameters() {
    let hash = hash_client_secret(&secret("s3cr3t")).unwrap();
    assert!(
        hash.to_string()
            .starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
        "{hash}"
    );
    assert!(hash.verify(&secret("s3cr3t")));
}

#[test]
fn hash_client_secret_salts_every_hash() {
    let first = hash_client_secret(&secret("s3cr3t")).unwrap();
    let second = hash_client_secret(&secret("s3cr3t")).unwrap();
    assert_ne!(first.to_string(), second.to_string());
}

#[test]
fn hash_client_secret_rejects_an_empty_secret() {
    assert_eq!(
        hash_client_secret(&secret("")).unwrap_err(),
        ClientSecretHashError::EmptySecret
    );
}

#[test]
fn hash_client_secret_reports_a_random_source_that_fails() {
    assert_eq!(
        hash_client_secret_with(&secret("s3cr3t"), &FAILING_RANDOM),
        Err(ClientSecretHashError::Hashing)
    );
}

#[test]
fn parse_accepts_an_argon2id_hash_and_keeps_its_text() {
    let text = cheap_hash("s3cr3t");
    let hash = ClientSecretHash::parse(&text).unwrap();
    assert_eq!(hash.to_string(), text);
}

#[test]
fn verify_uses_the_parameters_stored_in_the_hash() {
    let hash = ClientSecretHash::parse(&cheap_hash("s3cr3t")).unwrap();
    assert!(hash.verify(&secret("s3cr3t")));
}

#[test]
fn verify_rejects_another_secret() {
    let hash = ClientSecretHash::parse(&cheap_hash("s3cr3t")).unwrap();
    assert!(!hash.verify(&secret("s3cr3t ")));
    assert!(!hash.verify(&secret("")));
}

#[test]
fn parse_rejects_other_argon2_variants() {
    let argon2i = cheap_hash("s3cr3t").replacen("argon2id", "argon2i", 1);
    assert_eq!(
        ClientSecretHash::parse(&argon2i).unwrap_err(),
        ClientSecretHashError::NotArgon2id {
            algorithm: "argon2i".to_owned()
        }
    );
    let data_dependent = cheap_hash("s3cr3t").replacen("argon2id", "argon2d", 1);
    assert_eq!(
        ClientSecretHash::parse(&data_dependent).unwrap_err(),
        ClientSecretHashError::NotArgon2id {
            algorithm: "argon2d".to_owned()
        }
    );
}

#[test]
fn parse_rejects_text_that_is_not_a_complete_argon2id_phc_string() {
    let complete = cheap_hash("s3cr3t");
    let without_output = complete.rsplit_once('$').unwrap().0.to_owned();
    let cases = [
        String::new(),
        "s3cr3t".to_owned(),
        "$2b$12$R9h/cIPz0gi.URNNX3kh2OPST9/PgBkqquzi.Ss7KIUgO2t0jWMUW".to_owned(),
        "$argon2id$v=19$m=19456,t=2,p=1".to_owned(),
        without_output,
        complete.replacen("m=8", "m=banana", 1),
    ];
    for text in cases {
        assert_eq!(
            ClientSecretHash::parse(&text).unwrap_err(),
            ClientSecretHashError::Malformed,
            "{text}"
        );
    }
}

#[test]
fn client_secret_debug_output_is_redacted() {
    assert_eq!(
        format!("{:?}", secret("s3cr3t")),
        "ClientSecret(<redacted>)"
    );
}
