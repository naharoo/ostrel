# 0315. A JSON body that nests deeper than the message can hold is refused as `TooDeepToHold`

- Status: Accepted. Amends [0307](0307-the-json-nesting-is-bounded-by-a-bracket-scan-and-unknown-keys-are-listed-with-their-paths.md)
- Date: 2026-12-13

## Context

[ADR 0307](0307-the-json-nesting-is-bounded-by-a-bracket-scan-and-unknown-keys-are-listed-with-their-paths.md) bounds the brackets of the document at 64. That bounds the document, not the depth of the message it becomes. Inside a `google.protobuf.Struct` or `Value` one JSON level is two protobuf levels, so a body that clears the scan can still reach the decoder's own recursion limit of 100, from 51 levels of nesting. This is a different decision from the reader's treatment of unknown fields ([ADR 0314](0314-the-json-reader-denies-unknown-fields-as-the-policy-says.md)): it concerns what the message can hold, not what its schema lacks, so it is its own ADR.

This ADR amends [ADR 0307](0307-the-json-nesting-is-bounded-by-a-bracket-scan-and-unknown-keys-are-listed-with-their-paths.md).

## Decision

That refusal is told as `TooDeepToHold` (the JSON nests deeper than the message can hold), not as a body that is not JSON. The 64 of the scan is unchanged.

## Consequences

A deeply nested `Struct` is refused for its depth, and the caller is not told that valid JSON is not JSON.
