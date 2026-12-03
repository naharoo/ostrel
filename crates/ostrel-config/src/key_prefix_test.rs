use super::*;

#[test]
fn a_non_empty_key_prefix_is_accepted() {
    let prefix = KeyPrefix::new("ostrel:").unwrap();

    assert_eq!(prefix.as_str(), "ostrel:");
    assert_eq!(prefix.to_string(), "ostrel:");
}

#[test]
fn an_empty_key_prefix_is_rejected() {
    assert_eq!(KeyPrefix::new(""), Err(KeyPrefixError::Empty));
}
