use zeroize::Zeroize as _;

use super::*;

#[test]
fn a_plain_dek_holds_the_bytes_it_was_made_from() {
    let dek = DekPlain::from_bytes([7; DekPlain::LEN]);

    assert_eq!(dek.as_bytes(), &[7; 32]);
}

#[test]
fn a_plain_dek_never_shows_its_bytes_when_debug_printed() {
    let dek = DekPlain::from_bytes([7; DekPlain::LEN]);

    assert_eq!(format!("{dek:?}"), "DekPlain(..)");
}

#[test]
fn zeroizing_a_plain_dek_clears_every_byte() {
    let mut dek = DekPlain::from_bytes([7; DekPlain::LEN]);

    dek.zeroize();

    assert_eq!(dek.as_bytes(), &[0; 32]);
}

#[test]
fn a_generated_dek_is_thirty_two_random_bytes_and_two_of_them_differ() {
    let first = DekPlain::generate().expect("the system generator works");
    let second = DekPlain::generate().expect("the system generator works");

    assert_eq!(first.as_bytes().len(), 32);
    assert_ne!(first.as_bytes(), second.as_bytes());
    assert_ne!(first.as_bytes(), &[0; 32]);
}
