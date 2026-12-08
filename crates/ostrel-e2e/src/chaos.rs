//! A seeded source of what a chaos scenario hits.

pub const REPLAY_VAR: &str = "OSTREL_CHAOS_SEED";

pub const SEEDS: [u64; 8] = [0; 8];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unwritten")]
pub struct SeedRefused;

pub struct SplitMix64;

impl SplitMix64 {
    pub fn new(_seed: u64) -> Self {
        Self
    }

    #[expect(
        clippy::should_implement_trait,
        reason = "an infinite source, not an iterator"
    )]
    pub fn next(&mut self) -> u64 {
        0
    }
}

pub struct Chaos;

impl Chaos {
    pub fn seeded(_seed: u64) -> Self {
        Self
    }

    pub fn which_of<T: Copy, const N: usize>(&mut self, _name: &str, choices: [T; N]) -> T {
        choices[0]
    }

    pub fn at_which_of<T: Copy, const N: usize>(&mut self, _name: &str, choices: [T; N]) -> T {
        choices[0]
    }

    pub fn schedule(&self) -> String {
        String::new()
    }
}

pub fn seed_of_case(_case: usize, _replay: Option<&str>) -> Result<u64, SeedRefused> {
    Ok(0)
}

#[cfg(test)]
#[path = "chaos_test.rs"]
mod chaos_test;
