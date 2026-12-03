use redis::{ErrorKind, FromRedisValue, RedisResult, ServerErrorKind};

use crate::connection::PooledConnection;
use crate::error::ConnectError;
use crate::time::TimeSource;

/// The Lua scripts that perform the adapter's atomic state transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScriptName {
    Now,
    Migrate,
}

impl ScriptName {
    pub(crate) const ALL: [Self; 2] = [Self::Now, Self::Migrate];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Now => "now",
            Self::Migrate => "migrate",
        }
    }

    fn body(self) -> &'static str {
        match self {
            Self::Now => include_str!("scripts/now.lua"),
            Self::Migrate => include_str!("scripts/migrate.lua"),
        }
    }
}

pub(crate) struct Script {
    pub(crate) source: String,
    /// What Redis knows the script by once loaded.
    pub(crate) sha: String,
}

impl Script {
    fn new(name: ScriptName, time: &TimeSource) -> Self {
        let source = format!("{}\n{}", time.prelude(), name.body());
        let sha = redis::Script::new(&source).get_hash().to_owned();
        Self { source, sha }
    }
}

/// Every script, built for one time source, and how to run them.
pub(crate) struct Scripts {
    time: TimeSource,
    now: Script,
    migrate: Script,
}

impl Scripts {
    pub(crate) fn new(time: TimeSource) -> Self {
        Self {
            now: Script::new(ScriptName::Now, &time),
            migrate: Script::new(ScriptName::Migrate, &time),
            time,
        }
    }

    pub(crate) fn script(&self, name: ScriptName) -> &Script {
        match name {
            ScriptName::Now => &self.now,
            ScriptName::Migrate => &self.migrate,
        }
    }

    /// Loads every script, so the first invocations need no reload.
    pub(crate) async fn load_all(
        &self,
        connection: &mut PooledConnection<'_>,
    ) -> Result<(), ConnectError> {
        for name in ScriptName::ALL {
            load(connection, self.script(name))
                .await
                .map_err(|source| ConnectError::ScriptLoad {
                    script: name.as_str(),
                    source,
                })?;
        }
        Ok(())
    }

    /// Runs the script by its SHA1, loading it again first if Redis has forgotten it (after a restart, a
    /// failover or `SCRIPT FLUSH`).
    pub(crate) async fn run<T: FromRedisValue>(
        &self,
        connection: &mut PooledConnection<'_>,
        name: ScriptName,
        keys: &[String],
        args: &[String],
    ) -> RedisResult<T> {
        let script = self.script(name);
        let mut command = redis::cmd("EVALSHA");
        command.arg(&script.sha).arg(keys.len()).arg(keys).arg(args);
        if let Some(time) = self.time.script_time_arg() {
            command.arg(time);
        }
        match connection.query(&command).await {
            Err(error) if error.kind() == ErrorKind::Server(ServerErrorKind::NoScript) => {
                load(connection, script).await?;
                connection.query(&command).await
            }
            result => result,
        }
    }
}

async fn load(connection: &mut PooledConnection<'_>, script: &Script) -> RedisResult<()> {
    connection
        .query(redis::cmd("SCRIPT").arg("LOAD").arg(&script.source))
        .await
}

#[cfg(test)]
#[path = "scripts_test.rs"]
mod scripts_test;
