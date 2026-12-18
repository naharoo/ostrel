# 0637. A user's attributes reach a Responder typed, and a 64-bit integer exactly

- Status: Accepted. Supersedes [0279](0279-a-user-attribute-a-protobuf-value-cannot-hold-exactly-rejects-the-call.md)
- Date: 2026-12-17

## Context

`Identity.attributes` was a `google.protobuf.Struct`, whose numbers are doubles, so a call whose user held an integer above 2^53 was refused `INVALID_ARGUMENT` / `USER_ATTRIBUTE_NOT_REPRESENTABLE` ([ADR 0279](0279-a-user-attribute-a-protobuf-value-cannot-hold-exactly-rejects-the-call.md)). The maintainer did not strike the stage of M7c that builds typed values, and the node has no deployed peers, so the wire may change.

## Decision

`Identity` reserves field 2 and its name `attributes` and carries `map<string, AttributeValue> attributes = 4`; an `AttributeValue` is a oneof of `string`, `bool`, `sint64` and a `StringList`, the four types the auth crate normalizes an attribute to. The node builds the map without a failure, so `Rejection::UserAttributeNotRepresentable` and the detail code `USER_ATTRIBUTE_NOT_REPRESENTABLE` are gone. The Rust SDK's `AttributeValue` is `Bool`, `Int(i64)`, `String` and `StringList` with `as_bool`, `as_int`, `as_str` and `as_string_list`; the JSON shapes (null, number, list, map) are removed, and an `Identity` with no attributes has none. The other SDKs follow in M9. A value of no kind, which this node does not send, is left out by the SDK.

## Consequences

A Responder that read `as_number` reads `as_int`; a user whose subject-mapped id is 2^63 - 1 now reaches the Responder exactly, and a string that looks like a number stays a string. The sealed record of a call keeps the identity in the same message, so a call admitted by an older build and delivered by this one reads no attributes (no node runs an older build).
