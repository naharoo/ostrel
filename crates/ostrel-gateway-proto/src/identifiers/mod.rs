//! The identifier and value newtypes of the protocol. Each validates on construction, so code receiving
//! one never re-checks it.

mod attempt;
mod group;
mod op_id;
mod prefixed_id;
mod slot;

pub use crate::literals::OpIdLiteral;
pub use attempt::{AttemptNumber, AttemptNumberError, AttemptRef};
pub use group::{Branch, GroupName, GroupNameError};
pub use op_id::{ContractPackage, ContractPackageError, MAX_OP_NAMES_BYTES, OpId, OpIdError};
#[doc(hidden)]
pub use prefixed_id::sealed;
pub use prefixed_id::{CallId, CallKind, IdError, IdKind, PrefixedId, RegId, RegKind};
pub use slot::{SLOT_COUNT, Slot, SlotError};
