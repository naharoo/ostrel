# 0307. The JSON nesting is bounded by a scan of the brackets, and unknown keys are listed with their paths

- Status: Accepted; amended by [0314](0314-the-json-reader-denies-unknown-fields-as-the-policy-says.md), [0315](0315-a-json-body-that-nests-deeper-than-the-message-can-hold-is-refused-as-too-deep-to-hold.md)
- Date: 2026-12-13

## Context

[§24.6](../spec/24-edge-http.md) bounds the nesting of a request at 64 and rejects unknown keys. `serde_json` itself refuses nesting past 128 by recursion, and `prost-reflect` recurses further, so a body of a million opening brackets must be refused before either reads it.

## Decision

1. `json_to_protobuf` first scans the bytes, counting the brackets outside strings, and refuses a document that nests deeper than `MAX_JSON_DEPTH` (64) as `TooDeep`; the scan costs the length of the body and builds nothing.
2. Under the policy `REJECT` (and `UNSPECIFIED`) the document is walked against the message, through messages, lists and map values, and **every** key the message does not have is listed with its path (`parts[1].size`, `regions.eu.bogus`) in document order, in one refusal. Messages of the well-known types are judged by the reader.
3. Under `IGNORE` unknown keys are dropped. A field is read by its JSON name or its proto name, an `int64` from a string or a number, an enum by name or number.
4. The canonical JSON written for a result has every field, `int64` as a string, and leaves out a field the revision does not know.

## Consequences

A deep body costs a scan and a refusal. Unknown fields of a binary payload are kept in the hash, and JSON never carries them: an HTTP and a gRPC caller of different schemas hash differently, which is recorded in the milestone's risks and not closed here.
