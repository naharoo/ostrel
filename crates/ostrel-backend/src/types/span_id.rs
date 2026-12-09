use std::fmt;
use std::str::FromStr;

/// The id of a span: 8 bytes that are not all zero, as the W3C trace context has it.
///
/// The node draws the ids it stores on a call and on each attempt; a Backend keeps what it was given.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SpanId([u8; 8]);

/// Why bytes or text are not a span id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SpanIdError {
    #[error("a span id has 8 bytes, not {found}")]
    Length { found: usize },
    #[error("a span id must not be all zero")]
    AllZero,
    #[error("a span id is 16 lowercase hex digits")]
    NotHex,
}

impl SpanId {
    /// The id whose big-endian bytes are `number`, which is not zero.
    pub fn from_nonzero(number: std::num::NonZeroU64) -> Self {
        Self(number.get().to_be_bytes())
    }

    pub fn as_bytes(&self) -> &[u8; 8] {
        &self.0
    }
}

impl TryFrom<[u8; 8]> for SpanId {
    type Error = SpanIdError;

    fn try_from(bytes: [u8; 8]) -> Result<Self, Self::Error> {
        if bytes == [0; 8] {
            return Err(SpanIdError::AllZero);
        }
        Ok(Self(bytes))
    }
}

impl TryFrom<&[u8]> for SpanId {
    type Error = SpanIdError;

    fn try_from(bytes: &[u8]) -> Result<Self, Self::Error> {
        let bytes: [u8; 8] = bytes
            .try_into()
            .map_err(|_wrong_length| SpanIdError::Length { found: bytes.len() })?;
        Self::try_from(bytes)
    }
}

impl FromStr for SpanId {
    type Err = SpanIdError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let digits = text.as_bytes();
        if digits.len() != 16 {
            return Err(SpanIdError::NotHex);
        }
        let mut bytes = [0_u8; 8];
        let (pairs, _) = digits.as_chunks::<2>();
        for (byte, [high, low]) in bytes.iter_mut().zip(pairs) {
            *byte = (nibble(*high)? << 4) | nibble(*low)?;
        }
        Self::try_from(bytes)
    }
}

fn nibble(digit: u8) -> Result<u8, SpanIdError> {
    match digit {
        b'0'..=b'9' => Ok(digit - b'0'),
        b'a'..=b'f' => Ok(digit - b'a' + 10),
        _ => Err(SpanIdError::NotHex),
    }
}

impl fmt::Display for SpanId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for SpanId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SpanId")
            .field(&format_args!("{self}"))
            .finish()
    }
}

impl From<SpanIdError> for crate::BackendError {
    fn from(error: SpanIdError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

#[cfg(test)]
#[path = "span_id_test.rs"]
mod span_id_test;
