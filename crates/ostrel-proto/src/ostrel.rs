//! Types generated from `proto/ostrel`, in modules mirroring the protobuf packages: the `ostrel` package
//! (contract options) here, `ostrel.gateway.v1` in [`gateway::v1`] and `ostrel.internal.v1` in
//! [`internal::v1`].

#![expect(
    clippy::doc_markdown,
    reason = "prost-build writes the docs of generated items"
)]

include!(concat!(env!("OUT_DIR"), "/ostrel.rs"));

/// The `ostrel.gateway.v1` package: the Gateway service served by gRPC listeners.
pub mod gateway {
    /// Version 1 of the Gateway protocol.
    #[expect(
        unused_qualifications,
        clippy::allow_attributes,
        clippy::allow_attributes_without_reason,
        clippy::clone_on_ref_ptr,
        clippy::default_trait_access,
        clippy::large_enum_variant,
        clippy::too_many_lines,
        reason = "tonic-prost-build generates this module, including its own `#[allow]`s"
    )]
    pub mod v1 {
        include!(concat!(env!("OUT_DIR"), "/ostrel.gateway.v1.rs"));
    }
}

/// The `ostrel.internal.v1` package: records stored in the Backend, not a public contract.
pub mod internal {
    /// Version 1 of the internal records.
    #[expect(
        clippy::struct_excessive_bools,
        reason = "prost-build generates this module; `PolicySnapshot` mirrors the boolean Op Policy fields"
    )]
    pub mod v1 {
        include!(concat!(env!("OUT_DIR"), "/ostrel.internal.v1.rs"));
    }
}

/// The encoded `FileDescriptorSet` of every file under `proto/ostrel`, with its imports and source info.
pub const FILE_DESCRIPTOR_SET: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ostrel.fds.bin"));

#[cfg(test)]
#[path = "ostrel_test.rs"]
mod ostrel_test;
