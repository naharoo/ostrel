use ostrel_backend::types::{DekId, WrappedDek};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::Ts;
use prost::Message as _;
use redis::Value;

use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};
use crate::ttl::is_within_time_range;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum DekError {
    #[error("{dek_id:?} is not a DEK id")]
    NotAnId { dek_id: String },
    #[error(
        "DEK {dek_id} expires at {expires_at_unix_us} µs, outside the time range of Backend time"
    )]
    ExpiryOutOfRange {
        dek_id: String,
        expires_at_unix_us: i64,
    },
    #[error(
        "DEK {dek_id} expires at {expires_at_unix_us} µs, which is not after the Backend's time"
    )]
    NotInTheFuture {
        dek_id: String,
        expires_at_unix_us: i64,
    },
}

impl From<DekError> for BackendError {
    fn from(error: DekError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

/// The write of one wrapped DEK: its id, its expiry and its encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DekPut {
    args: ScriptArgs,
    dek_id: String,
    expires_at_unix_us: i64,
}

impl DekPut {
    pub(crate) fn new(dek: &WrappedDek) -> Result<Self, DekError> {
        if dek.dek_id.parse::<DekId>().is_err() {
            return Err(DekError::NotAnId {
                dek_id: dek.dek_id.clone(),
            });
        }
        let in_range = Ts::try_from(dek.expires_at_unix_us).is_ok_and(is_within_time_range);
        if !in_range {
            return Err(DekError::ExpiryOutOfRange {
                dek_id: dek.dek_id.clone(),
                expires_at_unix_us: dek.expires_at_unix_us,
            });
        }
        Ok(Self {
            args: ScriptArgs::new()
                .text(&dek.dek_id)
                .text(dek.expires_at_unix_us)
                .bytes(&dek.encode_to_vec()),
            dek_id: dek.dek_id.clone(),
            expires_at_unix_us: dek.expires_at_unix_us,
        })
    }

    pub(crate) fn args(&self) -> &ScriptArgs {
        &self.args
    }

    pub(crate) fn outcome(&self, reply: Value) -> Result<()> {
        let mut reply = Fields::new(ScriptName::PutDek, reply)?;
        let tag = reply.text()?;
        match tag.as_str() {
            "ok" => reply.finish(),
            "not_in_the_future" => Err(DekError::NotInTheFuture {
                dek_id: self.dek_id.clone(),
                expires_at_unix_us: self.expires_at_unix_us,
            }
            .into()),
            _ => Err(reply.unknown_tag(&tag)),
        }
    }
}

pub(crate) fn dek_args(id: &DekId) -> ScriptArgs {
    ScriptArgs::new().text(id)
}

pub(crate) fn stored_dek(reply: Value) -> Result<Option<WrappedDek>> {
    let mut reply = Fields::new(ScriptName::Dek, reply)?;
    let tag = reply.text()?;
    match tag.as_str() {
        "absent" => reply.finish().map(|()| None),
        "dek" => {
            let encoded = reply.bytes()?;
            reply.finish()?;
            WrappedDek::decode(encoded)
                .map(Some)
                .map_err(|undecodable| BackendError::Internal {
                    source: Box::new(undecodable),
                })
        }
        _ => Err(reply.unknown_tag(&tag)),
    }
}

#[cfg(test)]
#[path = "deks_test.rs"]
mod deks_test;
