use zeroize::ZeroizeOnDrop;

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

fn is_cleared_when_dropped<T: ZeroizeOnDrop>() {}

#[test]
fn a_plain_dek_is_cleared_by_its_type_when_it_is_dropped() {
    is_cleared_when_dropped::<DekPlain>();
}

#[test]
fn a_dek_is_made_from_a_slice_of_exactly_thirty_two_bytes() {
    assert_eq!(
        DekPlain::try_from_slice(&[3; 32]).map(|dek| *dek.as_bytes()),
        Some([3; 32])
    );
    for len in [0, 1, 31, 33, 64] {
        assert!(DekPlain::try_from_slice(&vec![3; len]).is_none(), "{len}");
    }
}
