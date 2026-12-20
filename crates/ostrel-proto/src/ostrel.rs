//! Types generated from `proto/ostrel/internal`, in modules mirroring the protobuf package `ostrel.internal.v1`.

/// The `ostrel.internal.v1` package: records stored in the Backend, not a public contract.
pub mod internal {
    /// Version 1 of the internal records.
    #[expect(
        clippy::doc_markdown,
        clippy::struct_excessive_bools,
        reason = "prost-build generates this module and writes the docs of its items; `PolicySnapshot` mirrors the boolean Op Policy fields"
    )]
    pub mod v1 {
        include!(concat!(env!("OUT_DIR"), "/ostrel.internal.v1.rs"));
    }
}

/// The encoded `FileDescriptorSet` of the records, with their imports and source info.
#[cfg(test)]
const FILE_DESCRIPTOR_SET: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ostrel.fds.bin"));

#[cfg(test)]
#[path = "ostrel_test.rs"]
mod ostrel_test;
