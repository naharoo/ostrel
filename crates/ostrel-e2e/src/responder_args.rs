//! The command line of the responder process, written by the test that starts it and read by the process.

/// Why a command line is not one a responder runs on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ArgsError {
    #[error("`{0}` is not an argument of the responder")]
    Unknown(String),
    #[error("`{0}` needs a value")]
    NoValue(String),
    #[error("`{flag}` is {value}, which is not a number")]
    NotANumber { flag: &'static str, value: String },
    #[error("`{flag}` is {value}, which is neither true nor false")]
    NotABoolean { flag: &'static str, value: String },
    #[error("`{value}` is not a label written as name=value")]
    NotALabel { value: String },
    #[error("the responder needs `{0}`")]
    Missing(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag names one contract the responder process also serves, read from its own command-line flag"
)]
pub struct ResponderArgs {
    pub endpoint: String,
    pub client_id: String,
    pub secret: String,
    pub group: String,
    pub capacity: u32,
    pub drain_timeout_ms: u64,
    /// Whether the responder also serves the shipping contract, which only a cluster that pushed it accepts.
    pub shipping: bool,
    /// Whether the responder also serves the broadcast contract, which only a cluster that pushed it accepts.
    pub broadcast: bool,
    /// Whether the responder also serves the `Notices` ops of the orders contract, which are Broadcasts a generated
    /// client calls.
    pub notices: bool,
    /// Whether the responder also serves the `Feed` streaming ops of the orders contract.
    pub feed: bool,
    /// Where the responder asks for its tokens, when that is not the token endpoint its endpoint serves: a
    /// relay in front of the gateway does not serve one.
    pub token_endpoint: Option<String>,
    /// How far the responder's clock runs ahead of the system clock, in milliseconds, or behind it when negative:
    /// the deadlines it reads of its attempts are measured against it.
    pub clock_ahead_ms: i64,
    /// The group in which the responder serves the shipping contract in a registration of its own, beside the one
    /// `shipping` asks for: one op served in two registrations of one Session. A cluster that pushed the shipping
    /// contract accepts it; the orders contract has no op a caller can target at a group.
    pub second_group: Option<String>,
    /// The label key each registration of the shipping contract declares, with the name of its group as the value:
    /// one key with a value for each registration of the Session.
    pub group_label_key: Option<String>,
    /// A label, with its name and value, that the registrations of the shipping and orders contracts in the
    /// responder's own group declare: the instance a call may prefer.
    pub instance_label: Option<(String, String)>,
}

/// The manual clock of a cluster, as a responder process follows it: the offset file its timers read instead of
/// the runtime's clock, and the name under which the process acknowledges each move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowedClock {
    pub file: String,
    pub token: String,
}

impl FollowedClock {
    /// The command line that [`ResponderArgs::parse_following`] reads back into this clock.
    pub fn to_args(&self) -> Vec<String> {
        vec![
            "--clock-file".to_owned(),
            self.file.clone(),
            "--clock-token".to_owned(),
            self.token.clone(),
        ]
    }
}

impl ResponderArgs {
    /// The arguments of a responder that runs on the runtime's clock.
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, ArgsError> {
        match Self::parse_following(args)? {
            (parsed, None) => Ok(parsed),
            (_parsed, Some(_clock)) => Err(ArgsError::Unknown("--clock-file".to_owned())),
        }
    }

    /// The arguments of a responder and the manual clock it follows, if the command line names one.
    pub fn parse_following(
        args: impl IntoIterator<Item = String>,
    ) -> Result<(Self, Option<FollowedClock>), ArgsError> {
        let mut endpoint = None;
        let mut client_id = None;
        let mut secret = None;
        let mut group = None;
        let mut capacity = None;
        let mut drain_timeout_ms = None;
        let mut shipping = false;
        let mut broadcast = false;
        let mut notices = false;
        let mut feed = false;
        let mut token_endpoint = None;
        let mut clock_ahead_ms = 0;
        let mut second_group = None;
        let mut group_label_key = None;
        let mut instance_label = None;
        let mut clock_file = None;
        let mut clock_token = None;
        let mut args = args.into_iter();
        while let Some(flag) = args.next() {
            let value = args
                .next()
                .ok_or_else(|| ArgsError::NoValue(flag.clone()))?;
            match flag.as_str() {
                "--endpoint" => endpoint = Some(value),
                "--client-id" => client_id = Some(value),
                "--secret" => secret = Some(value),
                "--group" => group = Some(value),
                "--capacity" => capacity = Some(number("--capacity", &value)?),
                "--drain-timeout-ms" => {
                    drain_timeout_ms = Some(number("--drain-timeout-ms", &value)?);
                }
                "--shipping" => shipping = boolean("--shipping", &value)?,
                "--broadcast" => broadcast = boolean("--broadcast", &value)?,
                "--notices" => notices = boolean("--notices", &value)?,
                "--feed" => feed = boolean("--feed", &value)?,
                "--token-endpoint" => token_endpoint = Some(value),
                "--clock-ahead-ms" => clock_ahead_ms = number("--clock-ahead-ms", &value)?,
                "--second-group" => second_group = Some(value),
                "--group-label-key" => group_label_key = Some(value),
                "--instance-label" => {
                    let (name, label) = value
                        .split_once('=')
                        .filter(|(name, label)| !name.is_empty() && !label.is_empty())
                        .ok_or_else(|| ArgsError::NotALabel {
                            value: value.clone(),
                        })?;
                    instance_label = Some((name.to_owned(), label.to_owned()));
                }
                "--clock-file" => clock_file = Some(value),
                "--clock-token" => clock_token = Some(value),
                _unknown => return Err(ArgsError::Unknown(flag)),
            }
        }
        let clock = match (clock_file, clock_token) {
            (Some(file), Some(token)) => Some(FollowedClock { file, token }),
            (None, None) => None,
            (Some(_), None) => return Err(ArgsError::Missing("--clock-token")),
            (None, Some(_)) => return Err(ArgsError::Missing("--clock-file")),
        };
        let parsed = Self {
            endpoint: endpoint.ok_or(ArgsError::Missing("--endpoint"))?,
            client_id: client_id.ok_or(ArgsError::Missing("--client-id"))?,
            secret: secret.ok_or(ArgsError::Missing("--secret"))?,
            group: group.ok_or(ArgsError::Missing("--group"))?,
            capacity: capacity.ok_or(ArgsError::Missing("--capacity"))?,
            drain_timeout_ms: drain_timeout_ms.unwrap_or(5_000),
            shipping,
            broadcast,
            notices,
            feed,
            token_endpoint,
            clock_ahead_ms,
            second_group,
            group_label_key,
            instance_label,
        };
        Ok((parsed, clock))
    }

    /// The command line that [`ResponderArgs::parse`] reads back into these arguments.
    pub fn to_args(&self) -> Vec<String> {
        let mut args = vec![
            "--endpoint".to_owned(),
            self.endpoint.clone(),
            "--client-id".to_owned(),
            self.client_id.clone(),
            "--secret".to_owned(),
            self.secret.clone(),
            "--group".to_owned(),
            self.group.clone(),
            "--capacity".to_owned(),
            self.capacity.to_string(),
            "--drain-timeout-ms".to_owned(),
            self.drain_timeout_ms.to_string(),
            "--shipping".to_owned(),
            self.shipping.to_string(),
            "--broadcast".to_owned(),
            self.broadcast.to_string(),
            "--notices".to_owned(),
            self.notices.to_string(),
            "--feed".to_owned(),
            self.feed.to_string(),
        ];
        if let Some(token_endpoint) = &self.token_endpoint {
            args.extend(["--token-endpoint".to_owned(), token_endpoint.clone()]);
        }
        if self.clock_ahead_ms != 0 {
            args.extend([
                "--clock-ahead-ms".to_owned(),
                self.clock_ahead_ms.to_string(),
            ]);
        }
        if let Some(second_group) = &self.second_group {
            args.extend(["--second-group".to_owned(), second_group.clone()]);
        }
        if let Some(key) = &self.group_label_key {
            args.extend(["--group-label-key".to_owned(), key.clone()]);
        }
        if let Some((name, value)) = &self.instance_label {
            args.extend(["--instance-label".to_owned(), format!("{name}={value}")]);
        }
        args
    }
}

fn boolean(flag: &'static str, value: &str) -> Result<bool, ArgsError> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _other => Err(ArgsError::NotABoolean {
            flag,
            value: value.to_owned(),
        }),
    }
}

fn number<T: std::str::FromStr>(flag: &'static str, value: &str) -> Result<T, ArgsError> {
    value.parse().map_err(|_unparsable| ArgsError::NotANumber {
        flag,
        value: value.to_owned(),
    })
}

#[cfg(test)]
#[path = "responder_args_test.rs"]
mod responder_args_test;
