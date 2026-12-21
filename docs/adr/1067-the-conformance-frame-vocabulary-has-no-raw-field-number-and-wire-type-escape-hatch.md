# 1067. The conformance frame vocabulary has no raw field number and wire type escape hatch

- Status: Accepted. Amended by [1069](1069-a-bare-number-on-an-enum-field-is-refused-so-that-raw-enum-is-the-only-way-a-scenario-writes-a-number-the-proto-does-not-name.md), [1071](1071-unset-is-accepted-only-where-a-field-has-presence-and-states-the-intent-of-leaving-the-field-out.md)
- Date: 2026-12-21

## Context

A scenario that sends what the spec forbids might also need a field number the message does not have, or a wire type the field does not use. Whether the vocabulary needs that escape hatch for the enums the SDKs decode decides whether it is built.

## Decision

No escape hatch is built. The forms of [1066](1066-a-scenario-writes-an-enum-number-the-proto-does-not-name-as-raw-enum-and-a-field-it-leaves-unset-as-unset.md), `$raw_enum` and `$unset` express every forbidden frame the enum readings need: an enum number outside the named values, a reserved number, a field a conformant node always sets left unset. A field number the message does not have is the unknown-field case, which every SDK ignores by the protocol buffers rules and which tells nothing about the SDK's own reading of an enum. A wire type that is not the field's is a frame no protobuf library of any language decodes into the message, so it tests the library and not the SDK.

## Consequences

The vocabulary stays closed over the protocol's own messages, and an unknown field in a frame is still refused at load. A later reading that does need a raw field adds its own form by a new decision and the refusals that go with it.

## Alternatives considered

- `$raw_field: {number, wire_type, value}`: refused for now; nothing in the enums needs it and it would let a scenario write bytes that no conformant message holds.
