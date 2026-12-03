use ring::rand::{SecureRandom, SystemRandom};

/// The random bytes client auth draws on for a token id, a signing key's seed and a client secret's salt: one
/// function, so tests pass a closure that fails. [`RandomSource::SYSTEM`] draws on the operating system.
#[derive(Clone, Copy)]
pub(crate) struct RandomSource<'a> {
    pub(crate) fill: &'a dyn Fn(&mut [u8]) -> Result<(), RandomUnavailable>,
}

/// The random source produced no bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the system random number generator failed")]
pub(crate) struct RandomUnavailable;

impl RandomSource<'static> {
    pub(crate) const SYSTEM: Self = Self { fill: &system_fill };
}

fn system_fill(dest: &mut [u8]) -> Result<(), RandomUnavailable> {
    SystemRandom::new()
        .fill(dest)
        .map_err(|_unavailable| RandomUnavailable)
}

#[cfg(test)]
#[path = "random_test.rs"]
mod random_test;
