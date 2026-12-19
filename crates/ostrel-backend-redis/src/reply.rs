use std::collections::VecDeque;
use std::str::FromStr;

use bytes::Bytes;
use ostrel_backend::types::{ForwardedToken, SpanId};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::Ts;
use ostrel_proto::ostrel::internal::v1::CallRecordInit;
use redis::Value;

use crate::error::RedisBackendError;
use crate::scripts::ScriptName;

/// Reads a script's reply, an array, field by field. Every field that is missing or of another shape than
/// expected fails as [`RedisBackendError::UnexpectedReply`] naming the script: the adapter and its scripts
/// disagree, so nothing about the transition is known.
///
/// Its `Debug` names the script and counts the fields left and shows no value, because a field may be the user
/// token a call forwards.
pub(crate) struct Fields {
    script: ScriptName,
    values: VecDeque<Value>,
}

impl std::fmt::Debug for Fields {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Fields")
            .field("script", &self.script)
            .field("remaining", &self.values.len())
            .finish_non_exhaustive()
    }
}

impl Fields {
    pub(crate) fn new(script: ScriptName, reply: Value) -> Result<Self> {
        let Value::Array(values) = reply else {
            return Err(unexpected(script, "an array", &reply));
        };
        Ok(Self {
            script,
            values: values.into(),
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Whether the next field is a string, without consuming it.
    pub(crate) fn next_is_bytes(&self) -> bool {
        matches!(self.values.front(), Some(Value::BulkString(_)))
    }

    pub(crate) fn bytes(&mut self) -> Result<Bytes> {
        let value = self.next("a string")?;
        let Value::BulkString(bytes) = value else {
            return Err(self.unexpected("a string", &value));
        };
        Ok(bytes.into())
    }

    pub(crate) fn text(&mut self) -> Result<String> {
        let bytes = self.bytes()?;
        String::from_utf8(bytes.to_vec()).map_err(|not_utf8| {
            self.unexpected("UTF-8 text", &Value::BulkString(not_utf8.into_bytes()))
        })
    }

    /// Text that must parse as `T`.
    pub(crate) fn parse<T: FromStr>(&mut self) -> Result<T> {
        let text = self.text()?;
        text.parse().map_err(|_unparsable| {
            self.unexpected(
                std::any::type_name::<T>(),
                &Value::BulkString(text.into_bytes()),
            )
        })
    }

    /// The forwarded token of a call, which a script sends as empty text for none. A field that is not text is
    /// reported by its kind and size, as every mismatch is: the value may be the token.
    pub(crate) fn forwarded_token(&mut self) -> Result<Option<ForwardedToken>> {
        let value = self.next("a forwarded token")?;
        let Value::BulkString(token) = value else {
            return Err(self.unexpected("a forwarded token", &value));
        };
        Ok((!token.is_empty()).then(|| ForwardedToken::new(token.into())))
    }

    /// The span id's 16 hex digits.
    pub(crate) fn span_id(&mut self) -> Result<SpanId> {
        let text = self.text()?;
        text.parse().map_err(|_unparsable| {
            self.unexpected("a span id", &Value::BulkString(text.into_bytes()))
        })
    }

    pub(crate) fn int(&mut self) -> Result<i64> {
        let value = self.next("an integer")?;
        let Value::Int(number) = value else {
            return Err(self.unexpected("an integer", &value));
        };
        Ok(number)
    }

    /// An integer that must fit `T`.
    pub(crate) fn number<T: TryFrom<i64>>(&mut self) -> Result<T> {
        let number = self.int()?;
        T::try_from(number).map_err(|_out_of_range| {
            self.unexpected(std::any::type_name::<T>(), &Value::Int(number))
        })
    }

    pub(crate) fn ts(&mut self) -> Result<Ts> {
        let micros = self.int()?;
        Ts::try_from(micros)
            .map_err(|_before_epoch| self.unexpected("a backend time", &Value::Int(micros)))
    }

    pub(crate) fn attempt_number(
        &mut self,
    ) -> Result<ostrel_gateway_proto::identifiers::AttemptNumber> {
        let number = self.int()?;
        u32::try_from(number)
            .ok()
            .and_then(|number| {
                ostrel_gateway_proto::identifiers::AttemptNumber::try_from(number).ok()
            })
            .ok_or_else(|| self.unexpected("an attempt number", &Value::Int(number)))
    }

    /// A call's record as `admit` stored it.
    pub(crate) fn call_record_init(&mut self) -> Result<CallRecordInit> {
        let bytes = self.bytes()?;
        <CallRecordInit as prost::Message>::decode(bytes.clone()).map_err(|_undecodable| {
            self.unexpected(
                "an encoded ostrel.internal.v1.CallRecordInit",
                &Value::BulkString(bytes.to_vec()),
            )
        })
    }

    /// A nested array, read the same way.
    pub(crate) fn nested(&mut self) -> Result<Self> {
        let value = self.next("an array")?;
        Self::new(self.script, value)
    }

    /// Every remaining field, each a nested array.
    pub(crate) fn rows(mut self) -> Result<Vec<Self>> {
        let mut rows = Vec::with_capacity(self.values.len());
        while !self.is_empty() {
            rows.push(self.nested()?);
        }
        Ok(rows)
    }

    /// Fails if fields are left over, which means the script replied with more than the adapter reads.
    pub(crate) fn finish(mut self) -> Result<()> {
        match self.values.pop_front() {
            None => Ok(()),
            Some(extra) => Err(self.unexpected("no more fields", &extra)),
        }
    }

    /// The error for a reply whose leading tag is not one the script sends.
    pub(crate) fn unknown_tag(&self, tag: &str) -> BackendError {
        self.unexpected_word("a known reply tag", tag)
    }

    /// The error for a field that holds a word of the script's own vocabulary (a state, a flag, a kind, an id): the
    /// word is shown, quoted, so that a mismatch tells it from the word of a neighbouring field, which
    /// [`unexpected`](Self::unexpected) cannot because a field it describes may be the user token of a call. Only a
    /// site that reads a field no token is written to may call it; a text that is longer than a word or has
    /// anything in it but graphic ASCII is described by its length even there.
    pub(crate) fn unexpected_word(&self, expected: &'static str, word: &str) -> BackendError {
        if word.len() <= MAX_SHOWN_WORD
            && word.chars().all(|character| character.is_ascii_graphic())
        {
            RedisBackendError::UnexpectedReply {
                script: self.script.as_str(),
                expected,
                found: format!("{word:?}"),
            }
            .into()
        } else {
            self.unexpected(expected, &Value::BulkString(word.as_bytes().to_vec()))
        }
    }

    fn next(&mut self, expected: &'static str) -> Result<Value> {
        self.values
            .pop_front()
            .ok_or_else(|| self.unexpected(expected, &Value::Nil))
    }

    /// The error for a field that was read but does not hold what the adapter expected.
    pub(crate) fn unexpected(&self, expected: &'static str, found: &Value) -> BackendError {
        unexpected(self.script, expected, found)
    }
}

/// The most bytes of a word a mismatch shows.
const MAX_SHOWN_WORD: usize = 64;

fn unexpected(script: ScriptName, expected: &'static str, found: &Value) -> BackendError {
    RedisBackendError::UnexpectedReply {
        script: script.as_str(),
        expected,
        found: described(found),
    }
    .into()
}

/// What a mismatched reply value is, which never includes its contents: a field of a reply may be the user token
/// of a call, and the error that names a mismatch reaches logs and callers. A string is its length, an array its
/// size, a number a number.
fn described(value: &Value) -> String {
    match value {
        Value::Nil => "nil".to_owned(),
        Value::Int(number) => format!("int({number})"),
        Value::Okay => "ok".to_owned(),
        Value::BulkString(bytes) => format!("bulk-string(<{} bytes>)", bytes.len()),
        Value::SimpleString(text) => format!("simple-string(<{} bytes>)", text.len()),
        Value::Array(items) => format!("array(<{} items>)", items.len()),
        Value::Set(items) => format!("set(<{} items>)", items.len()),
        Value::Map(pairs) => format!("map(<{} pairs>)", pairs.len()),
        Value::Attribute { .. } => "attribute".to_owned(),
        Value::Double(_) => "double".to_owned(),
        Value::Boolean(flag) => format!("boolean({flag})"),
        Value::VerbatimString { text, .. } => format!("verbatim-string(<{} bytes>)", text.len()),
        Value::BigNumber(_) => "big-number".to_owned(),
        Value::Push { .. } => "push".to_owned(),
        Value::ServerError(_) => "server-error".to_owned(),
        // `Value` is non-exhaustive: a kind a later version of the client adds is named, never printed.
        _ => "a value of another kind".to_owned(),
    }
}

#[cfg(test)]
#[path = "reply_test.rs"]
mod reply_test;
