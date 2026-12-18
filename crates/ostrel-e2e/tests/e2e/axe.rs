//! The vendored axe-core (MPL-2.0; its version, digest and licence are in `assets/axe-core/README.md`), held by
//! the tests that inject it and never compiled into the library or the product.

pub(crate) const AXE_CORE: &str = include_str!("../../assets/axe-core/axe.min.js");

#[test]
fn the_vendored_axe_core_is_the_file_its_record_names() {
    let digest = ring::digest::digest(&ring::digest::SHA256, AXE_CORE.as_bytes());
    let pairs: Vec<String> = digest
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();

    assert_eq!(
        pairs.concat(),
        "29348999450cdf2849a8e70b7912fc2da85a849da39c0d0d5394f51d4a9ed95c"
    );
    assert!(AXE_CORE.starts_with("/*! axe v4.14.1"));
}
