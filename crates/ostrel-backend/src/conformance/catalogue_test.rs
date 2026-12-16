use std::collections::BTreeSet;

const CATALOGUE: &str = include_str!("../../../../docs/spec/f-conformance-catalogue.md");
const WIRED: &str = include_str!("mod.rs");
const REDIS_TESTS: &str = include_str!("../../../ostrel-backend-redis/src/backend_test.rs");
const MEMORY_TESTS: &str = include_str!("../../../ostrel-backend-memory/src/backend_test.rs");

/// The numbers of the codes (`F12`) a text names, where a code is `F` and digits that no letter, digit or
/// underscore touches.
fn catalogue_codes(text: &str) -> BTreeSet<u32> {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut codes = BTreeSet::new();
    for (at, _) in text.match_indices('F') {
        let (before, from) = text.split_at(at);
        let after_f = from.strip_prefix('F').unwrap_or_default();
        let digits: String = after_f.chars().take_while(char::is_ascii_digit).collect();
        let tail = after_f.strip_prefix(digits.as_str()).unwrap_or_default();
        if !before.ends_with(is_word)
            && !tail.starts_with(is_word)
            && let Ok(number) = digits.parse()
        {
            codes.insert(number);
        }
    }
    codes
}

/// The numbers of the codes whose test (`f12_…`) the text lists for the adapters to run.
fn wired_codes(text: &str) -> BTreeSet<u32> {
    let mut codes = BTreeSet::new();
    for word in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
        let Some(rest) = word.strip_prefix('f') else {
            continue;
        };
        let Some((digits, name)) = rest.split_once('_') else {
            continue;
        };
        if !name.is_empty()
            && !digits.is_empty()
            && digits.chars().all(|c| c.is_ascii_digit())
            && let Ok(number) = digits.parse()
        {
            codes.insert(number);
        }
    }
    codes
}

/// Whether the catalogue says `code` was never assigned or is retired, so that no test is owed it.
fn is_given_up(catalogue: &str, code: u32) -> bool {
    if catalogue.contains(&format!("F{code} retired")) {
        return true;
    }
    catalogue.match_indices("never assigned").any(|(at, _)| {
        let sentence = catalogue
            .split_at(at)
            .0
            .rsplit(['.', '\n'])
            .next()
            .unwrap_or_default();
        catalogue_codes(sentence).contains(&code)
    })
}

/// Whether the catalogue says an adapter's own test, named in backticks, pins `code`, and an adapter has it.
fn is_pinned_by_an_adapter_test(catalogue: &str, code: u32, adapters: &[&str]) -> bool {
    let marker = format!("F{code} is a test of the ");
    let Some(at) = catalogue.find(&marker) else {
        return false;
    };
    let mut quoted = catalogue.split_at(at).1.split('`').skip(1).step_by(2);
    quoted.next().is_some_and(|name| {
        adapters
            .iter()
            .any(|source| source.contains(&format!("fn {name}(")))
    })
}

/// The list of tests `run_conformance!` expands for an adapter: the first arm of the macro alone, so that a
/// name that a `pub use` or a comment mentions is not taken for a wired test.
fn wiring_list(source: &str) -> &str {
    let arms = source
        .split_once("macro_rules! run_conformance")
        .map_or("", |(_before, arms)| arms);
    arms.split_once("($factory:expr; $($test:ident)")
        .map_or(arms, |(first, _second)| first)
}

fn untested(catalogue: &str, source: &str, adapters: &[&str]) -> Vec<u32> {
    let wired = wired_codes(wiring_list(source));
    catalogue_codes(catalogue)
        .into_iter()
        .filter(|code| {
            !wired.contains(code)
                && !is_given_up(catalogue, *code)
                && !is_pinned_by_an_adapter_test(catalogue, *code, adapters)
        })
        .collect()
}

#[test]
fn every_code_of_the_catalogue_has_a_test_run_on_both_adapters() {
    assert_eq!(
        untested(CATALOGUE, WIRED, &[REDIS_TESTS, MEMORY_TESTS]),
        Vec::<u32>::new()
    );
}

#[test]
fn the_catalogue_names_the_codes_the_check_is_about() {
    let codes = catalogue_codes(CATALOGUE);

    assert!(codes.contains(&1), "F1 is the first code");
    assert!(codes.contains(&69), "F69 is the last one added by crypto");
    assert!(codes.len() > 300, "{} codes found", codes.len());
}

#[test]
fn a_code_with_no_test_listed_is_found() {
    let catalogue = "F1 now; F2 put; F10 other; xF4, F5_x";
    let wired = macro_of("f1_now_is_monotonic, f10_other_thing");

    assert_eq!(untested(catalogue, &wired, &[]), vec![2]);
}

#[test]
fn a_test_whose_name_only_starts_like_a_code_is_no_test_of_it() {
    assert_eq!(
        untested(
            "F1 and F11",
            &macro_of("f11_a_test, f1x_not_it, f1_"),
            &[]
        ),
        vec![1]
    );
}

#[test]
fn hiding_the_test_of_one_code_from_the_wiring_is_found() {
    let test = "f1_now_is_monotonic_non_decreasing,";
    let (head, arms) = WIRED
        .split_once("macro_rules! run_conformance")
        .expect("the macro is in the file");
    assert!(head.contains(test), "a pub use names the test as well");
    assert_eq!(arms.matches(test).count(), 1, "the list names it once");
    let hidden = format!(
        "{head}macro_rules! run_conformance{}",
        arms.replacen(test, "", 1)
    );

    assert_eq!(
        untested(CATALOGUE, &hidden, &[REDIS_TESTS, MEMORY_TESTS]),
        vec![1]
    );
}

#[test]
fn a_test_named_only_outside_the_wiring_list_is_not_wired() {
    let source = "pub use x::{f1_a_test};\n// f2_b_test\nmacro_rules! run_conformance {\n    ($factory:expr) => { f(f3_c_test,) };\n    ($factory:expr; $($test:ident),+) => { f4_d_test };\n}";

    assert_eq!(
        wired_codes(wiring_list(source)),
        BTreeSet::from([3]),
        "neither a re-export, a comment nor the expansion arm is the list"
    );
}

#[test]
fn the_wiring_list_of_the_real_macro_holds_the_last_test_and_not_the_expansion_arm() {
    let list = wiring_list(WIRED);

    assert!(
        list.contains(
            "f64_stream_activity_is_published_for_each_direction_on_the_channel_of_its_call"
        )
    );
    assert!(!list.contains("::tokio::test"));
}

fn macro_of(names: &str) -> String {
    format!(
        "macro_rules! run_conformance {{ ($factory:expr) => {{ f({names}) }}; ($factory:expr; $($test:ident),+) => {{}} }}"
    )
}

#[test]
fn a_retired_or_never_assigned_code_is_owed_no_test() {
    let catalogue = "F1 now. F2, F3 and F4 were never assigned; F5 retired: gone. F6 x";

    assert_eq!(untested(catalogue, &macro_of(""), &[]), vec![1, 6]);
}

#[test]
fn a_code_an_adapters_own_test_pins_is_tested_only_where_that_test_exists() {
    let catalogue = "F7 is a test of the Redis adapter, `a_named_test`, and more";

    assert_eq!(
        untested(catalogue, &macro_of(""), &["async fn a_named_test() {}"]),
        Vec::<u32>::new()
    );
    assert_eq!(
        untested(catalogue, &macro_of(""), &["async fn another() {}"]),
        vec![7]
    );
}
