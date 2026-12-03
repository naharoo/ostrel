use super::*;

fn glob(pattern: &str) -> Glob {
    Glob::from(pattern)
}

#[test]
fn pattern_without_star_matches_only_the_identical_name() {
    let tonic = glob("tonic");

    assert!(tonic.matches("tonic"));
    assert!(!tonic.matches("tonic-build"));
    assert!(!tonic.matches("ton"));
    assert!(!tonic.matches("my-tonic"));
}

#[test]
fn trailing_star_matches_the_bare_prefix_and_any_suffix() {
    let tower = glob("tower*");

    assert!(tower.matches("tower"));
    assert!(tower.matches("tower-http"));
    assert!(tower.matches("towering"));
    assert!(!tower.matches("my-tower"));
}

#[test]
fn star_after_a_dash_requires_the_dash() {
    let hyper = glob("hyper-*");

    assert!(hyper.matches("hyper-util"));
    assert!(hyper.matches("hyper-"));
    assert!(!hyper.matches("hyper"));
}

#[test]
fn leading_star_matches_any_prefix() {
    let sys = glob("*-sys");

    assert!(sys.matches("openssl-sys"));
    assert!(sys.matches("-sys"));
    assert!(!sys.matches("sys"));
    assert!(!sys.matches("openssl-sys-extra"));
}

#[test]
fn inner_star_matches_between_prefix_and_suffix() {
    let kms = glob("aws-*-kms");

    assert!(kms.matches("aws-sdk-kms"));
    assert!(kms.matches("aws--kms"));
    assert!(!kms.matches("aws-kms"));
    assert!(!kms.matches("aws-sdk-kms-extra"));
}

#[test]
fn prefix_and_suffix_cannot_share_characters() {
    assert!(!glob("ab*ba").matches("aba"));
    assert!(glob("ab*ba").matches("abba"));
}

#[test]
fn several_stars_match_their_parts_in_order() {
    let pattern = glob("*a*b*");

    assert!(pattern.matches("xaxbx"));
    assert!(pattern.matches("ab"));
    assert!(!pattern.matches("ba"));
}

#[test]
fn repeated_parts_are_matched_without_backtracking_errors() {
    assert!(glob("a*b*b").matches("abb"));
    assert!(glob("*ab*ab").matches("abab"));
    assert!(!glob("*ab*ab").matches("ab"));
}

#[test]
fn consecutive_stars_behave_like_one() {
    assert!(glob("tower**").matches("tower-http"));
    assert!(glob("a**b").matches("ab"));
}

#[test]
fn lone_star_matches_every_name() {
    assert!(glob("*").matches("anything"));
    assert!(glob("*").matches(""));
}

#[test]
fn empty_pattern_matches_only_the_empty_name() {
    assert!(glob("").matches(""));
    assert!(!glob("").matches("tonic"));
}

#[test]
fn matching_is_case_sensitive() {
    assert!(!glob("Tonic").matches("tonic"));
}
