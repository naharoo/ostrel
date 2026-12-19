use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OpaqueIdError {
    #[error("{type_name} is empty")]
    Empty { type_name: &'static str },
}

macro_rules! opaque_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);

        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = OpaqueIdError;

            fn try_from(text: String) -> Result<Self, Self::Error> {
                if text.is_empty() {
                    return Err(OpaqueIdError::Empty {
                        type_name: stringify!($name),
                    });
                }
                Ok(Self(text))
            }
        }

        impl TryFrom<&str> for $name {
            type Error = OpaqueIdError;

            fn try_from(text: &str) -> Result<Self, Self::Error> {
                Self::try_from(text.to_owned())
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_tuple(stringify!($name)).field(&self.0).finish()
            }
        }
    };
}

opaque_id!(
    /// Identifies a responder instance: one Session to one node. The spec gives it no format, so any non-empty
    /// text the node chose is accepted.
    SessionId
);

opaque_id!(
    /// Identifies one `claim_invocations` request, so that a retried claim returns the same invocations.
    ClaimId
);

impl ClaimId {
    /// A new id that no other claim has, for a claim nobody repeats or releases.
    #[must_use]
    pub fn generate() -> Self {
        Self(ostrel_gateway_proto::identifiers::NodeId::generate().to_string())
    }
}

opaque_id!(
    /// Identifies an expiry entry within its `ExpiryKind`. The adapter chooses the text.
    ExpiryId
);

opaque_id!(
    /// Where a claim that stopped at its bound left each queue it was reading, which the next claim of the same
    /// registration passes back to go on from there. The adapter chooses the text and checks it when it comes back.
    ClaimContinuation
);

opaque_id!(
    /// Where the next page of a listing starts. The adapter chooses the text; callers pass it back unchanged.
    Cursor
);

#[cfg(test)]
#[path = "opaque_id_test.rs"]
mod opaque_id_test;
