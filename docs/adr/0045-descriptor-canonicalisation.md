# 0045. Descriptor canonicalisation

- Status: Proposed
- Date: 2026-12-03

## Context

The registry stores and hashes a contract's descriptor set in canonical form, and the codegen plugin embeds the same canonical set and content hash in generated code, so that both hashes compare equal ([§9.2](../spec/09-registry.md), [§30.8](../spec/30-sdks-codegen.md)). The spec lists four steps (strip `source_code_info`, populate missing `json_name`, sort files by name keeping messages and fields in declaration order, encode deterministically) and the hash format `sha256:<hex>`. It does not say what happens to options and to fields `descriptor.proto` does not define, what "deterministic" covers, how file names are compared, which `json_name` algorithm applies, or how malformed sets are treated.

Two facts shape the answer. First, `prost-types` drops every field its generated structs do not declare, which includes custom options such as `(ostrel.op)` (extensions of `MethodOptions`) and descriptor fields newer than the `descriptor.proto` it was generated from. Canonicalising through `prost-types` would silently delete the op options from the stored contract and give two contracts that differ only in options the same content hash. Second, protobuf's "deterministic serialization" is defined as "the same message gives the same bytes from the same binary", not as a canonical form across implementations.

## Decision

1. **One implementation.** `ostrel_proto::canonical_descriptor_set::canonicalize(&[u8])` takes an encoded `google.protobuf.FileDescriptorSet` and returns a `CanonicalDescriptorSet` (canonical bytes and `ContentHash`). It is the only canonicalisation in the workspace; a `ContentHash` is created only by it or parsed from text, never computed from arbitrary bytes, so a hash received from a responder is verified by canonicalising its set again.
2. **Nothing is dropped except source info.** The set is decoded as a dynamic message against `descriptor.proto` (`prost-reflect`), which keeps options, extensions and unknown fields. Only `source_code_info` is removed. Two sets that differ in any option or in a field Ostrel does not know therefore never share a content hash.
3. **Deterministic encoding.** Every message is encoded with known fields in field-number order, repeated scalars in their `descriptor.proto` form (unpacked), and fields unknown to `descriptor.proto` (including custom options) kept as received, grouped by field number in ascending order with their relative order within one number unchanged. Fields encoded out of order, or packed where `descriptor.proto` says unpacked, are normalised; option bytes are not re-encoded, so equivalent options encoded differently by two compilers may give different hashes (a new revision, never a wrong equality).
4. **Order.** Files are sorted by name in byte order (`B.proto` before `a.proto`). Every other repeated element (messages, fields, enum values, services, methods, dependencies, reserved ranges, options lists) keeps its order; reordering fields or messages changes the content hash.
5. **`json_name`.** A field or extension (in messages, nested messages and at file level) without `json_name` gets protoc's default: underscores are removed and the next character upper-cased, nothing else changes (`FIELD_NAME5` → `FIELDNAME5`, `_field` → `Field`, `field_1name` → `field1name`). A present `json_name`, even empty, is kept.
6. **Rejected input.** `canonicalize` fails with a typed `CanonicalizeError` when the bytes do not decode (including invalid UTF-8 in strings), when the set has no files, when a file has no or an empty name, when two files share a name (even if identical), and when a field without `json_name` has no or an empty name. It does not check that files link; that is the registry's parse-and-link step.
7. **Hash text.** `ContentHash` displays and parses only `sha256:` followed by exactly 64 lowercase hex digits, so equal hashes have equal text.

## Consequences

- Custom options survive storage and codegen embedding, and the registry can read `(ostrel.op)` from the stored canonical set.
- `ostrel-proto` depends on `prost-reflect` (already the registry's descriptor pool library) and `sha2`.
- The canonical bytes depend on the `descriptor.proto` that `prost-reflect` embeds: a field unknown today and known after an upgrade could be re-encoded differently (packed form, merged duplicates). A test pins the canonical bytes and hash of a fixed set so any such drift is caught when upgrading.
- Codegen must pass the raw `CodeGeneratorRequest.proto_file` bytes (wrapped as a `FileDescriptorSet`), not `prost-types` values, or it loses the options before canonicalising.

## Alternatives considered

- **Canonicalise `prost-types` values**: rejected; it deletes custom options and unknown fields, making different contracts hash equal and losing op options.
- **Re-encode options by resolving extensions from the set itself**: would make option encoding compiler-independent, but requires a linked pool before hashing and differs from protobuf's definition of deterministic encoding; not needed for any guarantee, since a spurious hash difference only creates a new revision.
- **Accept duplicate file names when the files are identical**: rejected; no compiler produces them, and accepting some duplicates but not others hides a malformed upload.
