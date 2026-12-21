use std::fmt;
use std::str::FromStr;

use crate::literals::OpIdLiteral;

/// The most bytes the names an op's frames carry may total: the op's full name, the full names of its request,
/// its response and each of its declared errors. A contract over it is refused (`OP_NAMES_TOO_LONG`), so that the
/// listener's `max_message_bytes` floor can count the identifiers a frame holds beside a payload at a cap.
pub const MAX_OP_NAMES_BYTES: usize = 2048;

/// The protobuf package naming a contract, e.g. `acme.orders.v2beta1`: dot-separated protobuf identifiers whose
/// last segment is the major version, `v[1-9][0-9]*` optionally followed by `(alpha|beta)[1-9][0-9]*`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContractPackage(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ContractPackageError {
    #[error("contract package is empty")]
    Empty,
    #[error("contract package segment `{segment}` is not a protobuf identifier")]
    InvalidSegment { segment: String },
    #[error(
        "contract package must end with a major version segment such as `v1` or `v2beta1`, found `{last_segment}`"
    )]
    MissingMajorVersion { last_segment: String },
}

impl ContractPackage {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for ContractPackage {
    type Err = ContractPackageError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.is_empty() {
            return Err(ContractPackageError::Empty);
        }
        if let Some(segment) = text
            .split('.')
            .find(|segment| !is_protobuf_identifier(segment))
        {
            return Err(ContractPackageError::InvalidSegment {
                segment: segment.to_owned(),
            });
        }
        let last_segment = text.rsplit('.').next().unwrap_or(text);
        if !is_major_version(last_segment) {
            return Err(ContractPackageError::MissingMajorVersion {
                last_segment: last_segment.to_owned(),
            });
        }
        Ok(Self(text.to_owned()))
    }
}

impl TryFrom<&str> for ContractPackage {
    type Error = ContractPackageError;

    fn try_from(text: &str) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl fmt::Display for ContractPackage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Identifies an operation: `<package>.<Service>/<Method>`, e.g. `acme.orders.v1.Orders/Create`.
/// Case-sensitive: two `OpId`s are equal exactly when their texts are.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OpId {
    package: ContractPackage,
    service: String,
    method: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum OpIdError {
    #[error("OpId is empty")]
    Empty,
    #[error("OpId must separate the service from the method with `/`")]
    MissingMethodSeparator,
    #[error("OpId has no method after `/`")]
    MissingMethod,
    #[error("OpId has no service before `/`")]
    MissingService,
    #[error("OpId has no package before the service")]
    MissingPackage,
    #[error("OpId service `{service}` is not a protobuf identifier")]
    InvalidService { service: String },
    #[error("OpId method `{method}` is not a protobuf identifier")]
    InvalidMethod { method: String },
    #[error("OpId package is invalid: {0}")]
    InvalidPackage(#[source] ContractPackageError),
}

impl OpId {
    pub fn package(&self) -> &ContractPackage {
        &self.package
    }

    pub fn service(&self) -> &str {
        &self.service
    }

    pub fn method(&self) -> &str {
        &self.method
    }
}

impl FromStr for OpId {
    type Err = OpIdError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.is_empty() {
            return Err(OpIdError::Empty);
        }
        let (qualified_service, method) = text
            .split_once('/')
            .ok_or(OpIdError::MissingMethodSeparator)?;
        if method.is_empty() {
            return Err(OpIdError::MissingMethod);
        }
        let (package, service) = qualified_service
            .rsplit_once('.')
            .ok_or(OpIdError::MissingPackage)?;
        if service.is_empty() {
            return Err(OpIdError::MissingService);
        }
        if package.is_empty() {
            return Err(OpIdError::MissingPackage);
        }
        if !is_protobuf_identifier(service) {
            return Err(OpIdError::InvalidService {
                service: service.to_owned(),
            });
        }
        if !is_protobuf_identifier(method) {
            return Err(OpIdError::InvalidMethod {
                method: method.to_owned(),
            });
        }
        Ok(Self {
            package: package.parse().map_err(OpIdError::InvalidPackage)?,
            service: service.to_owned(),
            method: method.to_owned(),
        })
    }
}

impl From<OpIdLiteral<'_>> for OpId {
    fn from(literal: OpIdLiteral<'_>) -> Self {
        Self {
            package: ContractPackage(literal.package.to_owned()),
            service: literal.service.to_owned(),
            method: literal.method.to_owned(),
        }
    }
}

impl TryFrom<&str> for OpId {
    type Error = OpIdError;

    fn try_from(text: &str) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl fmt::Display for OpId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}/{}", self.package, self.service, self.method)
    }
}

fn is_protobuf_identifier(text: &str) -> bool {
    let mut bytes = text.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn is_major_version(segment: &str) -> bool {
    let Some(numbered) = segment.strip_prefix('v') else {
        return false;
    };
    let (major, pre_release) = split_leading_number(numbered);
    if !is_positive_number_without_leading_zero(major) {
        return false;
    }
    if pre_release.is_empty() {
        return true;
    }
    let Some(pre_release_number) = pre_release
        .strip_prefix("alpha")
        .or_else(|| pre_release.strip_prefix("beta"))
    else {
        return false;
    };
    is_positive_number_without_leading_zero(pre_release_number)
}

fn split_leading_number(text: &str) -> (&str, &str) {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    text.split_at(digits)
}

fn is_positive_number_without_leading_zero(text: &str) -> bool {
    let mut bytes = text.bytes();
    bytes
        .next()
        .is_some_and(|first| matches!(first, b'1'..=b'9'))
        && bytes.all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
#[path = "op_id_test.rs"]
mod op_id_test;
