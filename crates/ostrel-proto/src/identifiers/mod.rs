//! Identifier and value newtypes shared by every Ostrel crate. Each validates on construction, so code receiving
//! one never re-checks it.

mod attempt;
mod group;
mod op_id;
mod prefixed_id;
mod ts;

pub use crate::literals::OpIdLiteral;
pub use attempt::{AttemptNumber, AttemptNumberError, AttemptRef};
pub use group::{Branch, GroupName, GroupNameError};
pub use op_id::{ContractPackage, ContractPackageError, MAX_OP_NAMES_BYTES, OpId, OpIdError};
pub use prefixed_id::{
    CallId, CallKind, DekId, DekKind, IdError, IdKind, NodeId, NodeKind, PrefixedId, RegId, RegKind,
};
pub use ts::{Ts, TsError};
