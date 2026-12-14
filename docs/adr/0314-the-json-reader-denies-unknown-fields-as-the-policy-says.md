# 0314. The JSON reader denies unknown fields as the policy says

- Status: Accepted. Amends [0307](0307-the-json-nesting-is-bounded-by-a-bracket-scan-and-unknown-keys-are-listed-with-their-paths.md)
- Date: 2026-12-13

## Context

[ADR 0307](0307-the-json-nesting-is-bounded-by-a-bracket-scan-and-unknown-keys-are-listed-with-their-paths.md) says under `REJECT` messages of the well-known types are "judged by the reader". The reader was built with `deny_unknown_fields(false)`, and in the locked `prost-reflect` that flag also decides the name of an enum value and the members of a well-known type. With it off the reader judged nothing: under `REJECT`, `{"level":"URGNET"}` was admitted with `level` at its default, hashed and delivered to the Responder as though the caller had meant the default, and an unknown member of an `Any` was dropped.

This ADR amends [ADR 0307](0307-the-json-nesting-is-bounded-by-a-bracket-scan-and-unknown-keys-are-listed-with-their-paths.md).

## Decision

1. The reader's `deny_unknown_fields` is `true` wherever the policy is `REJECT` or `UNSPECIFIED` and `false` only under `IGNORE`.
2. The walk against the message still lists every unknown key with its path first. What the walk cannot see, the name of an enum value that the message does not have and an unknown member of a well-known type, is refused by the reader as `INVALID_ARGUMENT` naming the offending value or member.
3. Under `IGNORE` an unknown enum name leaves the field at its default and an unknown member of a well-known type is dropped, as the policy says.

## Consequences

The claim of decision 2 of ADR 0307 is true and is tested in both directions. A mistyped enum name is refused instead of being delivered as the default.
