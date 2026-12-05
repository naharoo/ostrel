use ostrel_auth::client::{ClientSecret, ClientSecretHash};

use super::*;

fn read(input: &str) -> Result<String, SecretReadError> {
    secret_from(&mut input.as_bytes())
}

#[test]
fn the_secret_is_what_was_read_without_its_line_ending() {
    assert_eq!(read("s3cr3t\n").as_deref(), Ok("s3cr3t"));
    assert_eq!(read("s3cr3t\r\n").as_deref(), Ok("s3cr3t"));
    assert_eq!(read("s3cr3t").as_deref(), Ok("s3cr3t"));
}

#[test]
fn a_carriage_return_that_is_not_part_of_a_line_ending_belongs_to_the_secret() {
    assert_eq!(read("s3cr3t\r").as_deref(), Ok("s3cr3t\r"));
    assert_eq!(read("s3cr3t\r\r\n").as_deref(), Ok("s3cr3t\r"));
    assert_eq!(read("\r").as_deref(), Ok("\r"));
}

#[test]
fn only_the_last_line_ending_is_dropped() {
    assert_eq!(read("two\nlines\n").as_deref(), Ok("two\nlines"));
    assert_eq!(read(" padded \n").as_deref(), Ok(" padded "));
}

#[test]
fn a_secret_with_nothing_in_it_is_refused() {
    assert_eq!(read(""), Err(SecretReadError::Empty));
    assert_eq!(read("\n"), Err(SecretReadError::Empty));
    assert_eq!(read("\r\n"), Err(SecretReadError::Empty));
    assert_eq!(
        SecretReadError::Empty.to_string(),
        "the secret read from stdin is empty"
    );
}

#[test]
fn a_secret_that_is_not_text_is_refused() {
    assert_eq!(
        secret_from(&mut &b"\xff\xfe"[..]),
        Err(SecretReadError::NotText)
    );
    assert_eq!(
        SecretReadError::NotText.to_string(),
        "the secret read from stdin is not utf-8 text"
    );
}

#[test]
fn a_stdin_that_cannot_be_read_is_reported_as_such() {
    struct Unreadable;

    impl Read for Unreadable {
        fn read(&mut self, _buffer: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("the pipe broke"))
        }
    }

    assert_eq!(
        secret_from(&mut Unreadable),
        Err(SecretReadError::Unreadable)
    );
}

#[test]
fn the_printed_hash_verifies_the_secret_it_was_made_of() {
    let hash = hash_from(&mut &b"s3cr3t\n"[..]).expect("the secret hashes");

    assert!(
        ClientSecretHash::parse(&hash)
            .expect("the hash parses")
            .verify(&ClientSecret::new("s3cr3t".to_owned()))
    );
}
