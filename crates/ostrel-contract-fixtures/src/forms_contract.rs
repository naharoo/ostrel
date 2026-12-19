//! A sixth example contract, `acme.forms.v1`, whose request holds a double, a Timestamp, a Duration, an Any and
//! bytes, and whose response has a field its next revision reserves. The fixtures crate carries no generated stub of
//! it: the contract is its messages, its descriptor sets and the ids of its ops.

/// The package a push of the contract names.
pub const PACKAGE: &str = "acme.forms.v1";

/// The message types `prost-build` generates for the contract.
pub mod pb {
    include!(concat!(env!("OUT_DIR"), "/acme.forms.v1.rs"));
}

/// The canonical descriptor set of the first revision of the contract.
pub const DESCRIPTOR_SET: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/acme.forms.v1.descriptor"));

/// The content hash of [`DESCRIPTOR_SET`], which a responder registers the contract by.
pub const CONTENT_HASH: &str = include_str!(concat!(env!("OUT_DIR"), "/acme.forms.v1.hash"));

/// The canonical descriptor set of the revision after [`DESCRIPTOR_SET`], whose `Confirmation` no longer has
/// its `note`.
pub const NEXT_DESCRIPTOR_SET: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/acme.forms.v1.next.descriptor"));

/// The ids of the ops of the contract.
pub struct Bookings;

impl Bookings {
    /// Deduplicated by a key the caller gives in a header.
    pub const BOOK: &'static str = "acme.forms.v1.Bookings/Book";
    /// Takes no key.
    pub const HOLD: &'static str = "acme.forms.v1.Bookings/Hold";
    /// Exposed under the label `private` only.
    pub const AUDIT: &'static str = "acme.forms.v1.Bookings/Audit";
}

#[cfg(test)]
#[path = "forms_contract_test.rs"]
mod forms_contract_test;
