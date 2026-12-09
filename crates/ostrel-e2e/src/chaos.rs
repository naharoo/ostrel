//! A seeded source of what a chaos scenario hits, and at which ordered point of the scenario.
//!
//! A seed decides what is hit (which node, which responder, which notification) and at which point the
//! scenario observed (a condition, such as "the attempt is claimed"), never a moment in time. The generator is
//! splitmix64 and every draw is a remainder of one of its outputs, so a seed means the same schedule on every
//! machine and in every release of the harness. A failing seed is replayed by naming it in [`REPLAY_VAR`], which
//! a test reads once in its own setup and passes down.

use std::fmt::Debug;

/// The environment variable that replaces the seed of every chaos case with one the person replaying names.
pub const REPLAY_VAR: &str = "OSTREL_CHAOS_SEED";

/// The seeds every chaos scenario runs, one nextest case each. A scenario's own test asserts that these
/// choose every point and every victim it draws.
pub const SEEDS: [u64; 8] = [1, 2, 3, 4, 5, 6, 7, 23];

/// Why a case has no seed to run with.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SeedRefused {
    #[error("{REPLAY_VAR} holds `{text}`, which is no unsigned 64-bit number")]
    NotANumber { text: String },
    #[error("case {case} has no committed seed: there are {committed}")]
    NoSuchCase { case: usize, committed: usize },
}

/// The seed case number `case` runs with: its committed seed, or `replay` when the person replaying names one.
pub fn seed_of_case(case: usize, replay: Option<&str>) -> Result<u64, SeedRefused> {
    if let Some(text) = replay {
        return text
            .trim()
            .parse()
            .map_err(|_unparsable| SeedRefused::NotANumber {
                text: text.to_owned(),
            });
    }
    SEEDS.get(case).copied().ok_or(SeedRefused::NoSuchCase {
        case,
        committed: SEEDS.len(),
    })
}

/// The splitmix64 generator. Its algorithm is part of what a seed means and never changes.
#[derive(Debug, Clone)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    #[expect(
        clippy::should_implement_trait,
        reason = "an infinite source is not an iterator, and no `Option` is wanted"
    )]
    pub fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.state;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^ (mixed >> 31)
    }
}

/// The draws of one scenario, which it prints when it fails.
#[derive(Debug, Clone)]
pub struct Chaos {
    seed: u64,
    generator: SplitMix64,
    draws: Vec<(&'static str, String, String)>,
}

impl Chaos {
    pub fn seeded(seed: u64) -> Self {
        Self {
            seed,
            generator: SplitMix64::new(seed),
            draws: Vec::new(),
        }
    }

    /// One of `choices`, named `name` in the schedule: which node, which responder, which notification.
    pub fn which_of<T: Copy + Debug, const N: usize>(&mut self, name: &str, choices: [T; N]) -> T {
        self.draw("", name, choices)
    }

    /// One of `points`, the conditions of the scenario at which the fault lands, named `name` in the schedule.
    pub fn at_which_of<T: Copy + Debug, const N: usize>(
        &mut self,
        name: &str,
        points: [T; N],
    ) -> T {
        self.draw("at ", name, points)
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "the index is a remainder of N, and N is not zero by the assertion above it"
    )]
    fn draw<T: Copy + Debug, const N: usize>(
        &mut self,
        prefix: &'static str,
        name: &str,
        choices: [T; N],
    ) -> T {
        const { assert!(N > 0, "a draw needs something to choose from") };
        let index = usize::try_from(self.generator.next() % N as u64).unwrap_or_default();
        let chosen = choices[index];
        self.draws
            .push((prefix, name.to_owned(), format!("{chosen:?}")));
        chosen
    }

    /// The seed and every draw, in order, for a failure message and for the person replaying it.
    pub fn schedule(&self) -> String {
        let mut text = format!("seed {}", self.seed);
        for (position, (prefix, name, chosen)) in self.draws.iter().enumerate() {
            let separator = if position == 0 { ": " } else { "; " };
            text = format!("{text}{separator}{prefix}{name} = {chosen}");
        }
        text
    }
}

#[cfg(test)]
#[path = "chaos_test.rs"]
mod chaos_test;
