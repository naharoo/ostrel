use super::*;

const EMPTY_INPUT_DIGEST: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

fn leading_digest_characters(count: usize) -> String {
    EMPTY_INPUT_DIGEST.chars().take(count).collect()
}

#[test]
fn of_canonical_bytes_is_sha256_prefix_and_lowercase_hex_digest() {
    let content_hash = ContentHash::of_canonical_bytes(b"");

    assert_eq!(
        content_hash.as_str(),
        format!("sha256:{EMPTY_INPUT_DIGEST}")
    );
}

#[test]
fn display_writes_the_text_form() {
    let content_hash = ContentHash::of_canonical_bytes(b"");

    assert_eq!(
        content_hash.to_string(),
        format!("sha256:{EMPTY_INPUT_DIGEST}")
    );
}

#[test]
fn from_str_accepts_the_text_form_it_displays() {
    let content_hash = ContentHash::of_canonical_bytes(b"canonical bytes");

    let parsed: ContentHash = content_hash.to_string().parse().unwrap();

    assert_eq!(parsed, content_hash);
}

#[test]
fn try_from_str_accepts_a_valid_content_hash() {
    let text = format!("sha256:{EMPTY_INPUT_DIGEST}");

    let parsed = ContentHash::try_from(text.as_str()).unwrap();

    assert_eq!(parsed.as_str(), text);
}

#[test]
fn from_str_rejects_an_empty_string() {
    assert_eq!(
        "".parse::<ContentHash>(),
        Err(ContentHashError::MissingAlgorithmPrefix)
    );
}

#[test]
fn from_str_rejects_a_digest_without_the_algorithm_prefix() {
    assert_eq!(
        EMPTY_INPUT_DIGEST.parse::<ContentHash>(),
        Err(ContentHashError::MissingAlgorithmPrefix)
    );
}

#[test]
fn from_str_rejects_another_algorithm() {
    assert_eq!(
        format!("sha512:{EMPTY_INPUT_DIGEST}").parse::<ContentHash>(),
        Err(ContentHashError::MissingAlgorithmPrefix)
    );
}

#[test]
fn from_str_rejects_an_upper_case_algorithm_prefix() {
    assert_eq!(
        format!("SHA256:{EMPTY_INPUT_DIGEST}").parse::<ContentHash>(),
        Err(ContentHashError::MissingAlgorithmPrefix)
    );
}

#[test]
fn from_str_rejects_an_empty_digest() {
    assert_eq!(
        "sha256:".parse::<ContentHash>(),
        Err(ContentHashError::WrongDigestLength { length: 0 })
    );
}

#[test]
fn from_str_rejects_a_digest_one_character_short() {
    let digest = leading_digest_characters(63);

    assert_eq!(
        format!("sha256:{digest}").parse::<ContentHash>(),
        Err(ContentHashError::WrongDigestLength { length: 63 })
    );
}

#[test]
fn from_str_rejects_a_digest_one_character_long() {
    assert_eq!(
        format!("sha256:{EMPTY_INPUT_DIGEST}0").parse::<ContentHash>(),
        Err(ContentHashError::WrongDigestLength { length: 65 })
    );
}

#[test]
fn from_str_rejects_upper_case_hex_digits() {
    let digest = EMPTY_INPUT_DIGEST.replacen('e', "E", 1);

    assert_eq!(
        format!("sha256:{digest}").parse::<ContentHash>(),
        Err(ContentHashError::InvalidDigestCharacter {
            character: 'E',
            position: 0
        })
    );
}

#[test]
fn from_str_rejects_a_non_hex_character_and_reports_its_position_in_the_digest() {
    let digest = format!("{}g", leading_digest_characters(63));

    assert_eq!(
        format!("sha256:{digest}").parse::<ContentHash>(),
        Err(ContentHashError::InvalidDigestCharacter {
            character: 'g',
            position: 63
        })
    );
}

#[test]
fn from_str_rejects_a_multi_byte_character_in_the_digest() {
    let digest = format!("{}é", leading_digest_characters(62));

    assert_eq!(
        format!("sha256:{digest}").parse::<ContentHash>(),
        Err(ContentHashError::InvalidDigestCharacter {
            character: 'é',
            position: 62
        })
    );
}
