use super::*;

const POINTS: [&str; 4] = ["admitted", "dispatched", "running", "result written"];
const VICTIMS: [&str; 3] = ["node 0", "node 1", "node 2"];

fn draws_of(seed: u64) -> (&'static str, &'static str) {
    let mut chaos = Chaos::seeded(seed);
    (
        chaos.at_which_of("point", POINTS),
        chaos.which_of("victim", VICTIMS),
    )
}

#[test]
fn the_generator_is_splitmix64_so_a_seed_means_the_same_schedule_for_ever() {
    let mut generator = SplitMix64::new(0);

    assert_eq!(generator.next(), 0xE220_A839_7B1D_CDAF);
    assert_eq!(generator.next(), 0x6E78_9E6A_A1B9_65F4);
    assert_eq!(generator.next(), 0x06C4_5D18_8009_454F);
}

#[test]
fn a_seed_gives_the_same_draws_every_time() {
    assert_eq!(draws_of(5), draws_of(5));
    assert_eq!(draws_of(u64::MAX), draws_of(u64::MAX));
}

#[test]
fn two_seeds_give_different_schedules_somewhere() {
    let schedules: std::collections::BTreeSet<_> = (1..=8).map(draws_of).collect();

    assert!(schedules.len() > 1, "{schedules:?}");
}

#[test]
fn a_draw_is_one_of_the_choices_it_was_given() {
    for seed in 0..64 {
        let (point, victim) = draws_of(seed);

        assert!(POINTS.contains(&point), "{point}");
        assert!(VICTIMS.contains(&victim), "{victim}");
    }
}

#[test]
fn the_committed_seeds_choose_every_point_and_every_victim_at_least_once() {
    let points: std::collections::BTreeSet<_> =
        SEEDS.iter().map(|seed| draws_of(*seed).0).collect();
    let victims: std::collections::BTreeSet<_> =
        SEEDS.iter().map(|seed| draws_of(*seed).1).collect();

    assert_eq!(points, POINTS.into_iter().collect());
    assert_eq!(victims, VICTIMS.into_iter().collect());
}

#[test]
fn the_committed_seeds_are_eight_and_distinct() {
    let distinct: std::collections::BTreeSet<_> = SEEDS.iter().collect();

    assert_eq!(SEEDS.len(), 8);
    assert_eq!(distinct.len(), 8);
}

#[test]
fn a_choice_of_one_is_that_choice_whatever_the_seed() {
    for seed in 0..16 {
        assert_eq!(Chaos::seeded(seed).which_of("only", ["x"]), "x");
    }
}

#[test]
fn the_schedule_names_the_seed_and_every_draw_in_order() {
    let mut chaos = Chaos::seeded(3);
    let point = chaos.at_which_of("point", POINTS);
    let victim = chaos.which_of("victim", VICTIMS);

    assert_eq!(
        chaos.schedule(),
        format!("seed 3: at point = {point:?}; victim = {victim:?}")
    );
}

#[test]
fn a_schedule_before_any_draw_names_only_the_seed() {
    assert_eq!(Chaos::seeded(9).schedule(), "seed 9");
}

#[test]
fn the_seed_of_a_case_is_its_committed_seed_when_no_replay_is_asked() {
    for (case, seed) in SEEDS.iter().enumerate() {
        assert_eq!(seed_of_case(case, None), Ok(*seed));
    }
}

#[test]
fn a_replay_seed_replaces_the_seed_of_every_case() {
    assert_eq!(seed_of_case(0, Some("12345")), Ok(12345));
    assert_eq!(seed_of_case(7, Some("12345")), Ok(12345));
    assert_eq!(
        seed_of_case(3, Some(" 18446744073709551615 ")),
        Ok(u64::MAX)
    );
}

#[test]
fn a_replay_seed_that_is_no_number_is_refused_naming_the_variable_and_the_text() {
    let refused = seed_of_case(0, Some("seven")).unwrap_err();

    assert_eq!(
        refused.to_string(),
        "OSTREL_CHAOS_SEED holds `seven`, which is no unsigned 64-bit number"
    );
}

#[test]
fn an_empty_replay_seed_is_refused_not_ignored() {
    assert_eq!(
        seed_of_case(0, Some("")).unwrap_err().to_string(),
        "OSTREL_CHAOS_SEED holds ``, which is no unsigned 64-bit number"
    );
}

#[test]
fn a_case_past_the_committed_seeds_is_refused() {
    assert_eq!(
        seed_of_case(8, None).unwrap_err().to_string(),
        "case 8 has no committed seed: there are 8"
    );
}
