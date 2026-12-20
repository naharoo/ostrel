//! The command line of the fixtures, written by the matrix and read by the fixtures of the Rust SDK. Every
//! port reads the same words.

use crate::polyglot::exchange::{Exchange, UnknownExchange};

/// Why a command line is not one a fixture of the matrix runs on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ArgsError {
    #[error("`{0}` is not an argument of a matrix fixture")]
    Unknown(String),
    #[error("`{0}` needs a value")]
    NoValue(String),
    #[error("a matrix fixture needs `{0}`")]
    Missing(&'static str),
    #[error(transparent)]
    Exchange(#[from] UnknownExchange),
}

/// What a responder fixture is told: where the gateway is, who it is, and the group it serves in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponderFixtureArgs {
    pub endpoint: String,
    pub client_id: String,
    pub secret: String,
    pub group: String,
}

/// What a caller fixture is told: where the gateway is, who it is, and the exchange it performs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallerFixtureArgs {
    pub endpoint: String,
    pub client_id: String,
    pub secret: String,
    pub exchange: Exchange,
}

/// The flags every fixture takes, and the one its role adds.
struct Read {
    endpoint: Option<String>,
    client_id: Option<String>,
    secret: Option<String>,
    own: Option<String>,
}

impl Read {
    /// Reads `args`, where `own` is the flag of the role: everything else is refused.
    fn of(
        own_flag: &'static str,
        args: impl IntoIterator<Item = String>,
    ) -> Result<Self, ArgsError> {
        let mut read = Self {
            endpoint: None,
            client_id: None,
            secret: None,
            own: None,
        };
        let mut args = args.into_iter();
        while let Some(flag) = args.next() {
            let value = args
                .next()
                .ok_or_else(|| ArgsError::NoValue(flag.clone()))?;
            match flag.as_str() {
                "--endpoint" => read.endpoint = Some(value),
                "--client-id" => read.client_id = Some(value),
                "--secret" => read.secret = Some(value),
                named if named == own_flag => read.own = Some(value),
                _unknown => return Err(ArgsError::Unknown(flag)),
            }
        }
        Ok(read)
    }

    /// The three flags every fixture needs, and the value of the one its role adds.
    fn shared(self, own_flag: &'static str) -> Result<(String, String, String, String), ArgsError> {
        Ok((
            self.endpoint.ok_or(ArgsError::Missing("--endpoint"))?,
            self.client_id.ok_or(ArgsError::Missing("--client-id"))?,
            self.secret.ok_or(ArgsError::Missing("--secret"))?,
            self.own.ok_or(ArgsError::Missing(own_flag))?,
        ))
    }
}

impl ResponderFixtureArgs {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, ArgsError> {
        let (endpoint, client_id, secret, group) = Read::of("--group", args)?.shared("--group")?;
        Ok(Self {
            endpoint,
            client_id,
            secret,
            group,
        })
    }
}

impl CallerFixtureArgs {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, ArgsError> {
        let (endpoint, client_id, secret, exchange) =
            Read::of("--exchange", args)?.shared("--exchange")?;
        Ok(Self {
            endpoint,
            client_id,
            secret,
            exchange: Exchange::read(&exchange)?,
        })
    }
}

#[cfg(test)]
#[path = "fixture_args_test.rs"]
mod fixture_args_test;
