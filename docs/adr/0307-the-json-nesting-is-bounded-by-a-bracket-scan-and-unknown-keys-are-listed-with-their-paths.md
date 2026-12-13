# 0307. The JSON nesting is bounded by a scan of the brackets, and unknown keys are listed with their paths

- Status: Accepted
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

## Amendment (2026-12-13, the review of stage 2 of M5a)

1. **Decision 2 was untrue as written.** It said messages of the well-known types are "judged by the reader", but the reader was built with `deny_unknown_fields(false)`, and in the locked `prost-reflect` that flag also decides the name of an enum value and the members of a well-known type. With it off the reader judged nothing: under `REJECT`, `{"level":"URGNET"}` was admitted with `level` at its default, hashed and delivered to the Responder as though the caller had meant the default, and an unknown member of an `Any` was dropped.
2. **What it is now.** The reader's `deny_unknown_fields` is `true` wherever the policy is `REJECT` or `UNSPECIFIED` and `false` only under `IGNORE`. The walk against the message still lists every unknown key with its path first; what the walk cannot see, the name of an enum value that the message does not have and an unknown member of a well-known type, is refused by the reader as `INVALID_ARGUMENT` naming the offending value or member. Under `IGNORE` an unknown enum name leaves the field at its default and an unknown member of a well-known type is dropped, as the policy says. The claim of decision 2 is now true, and is tested in both directions.

## Amendment (2026-12-13, the second fix round of stage 2 of M5a)

The scan bounds the brackets of the document, not the depth of the message it becomes. Inside a `google.protobuf.Struct` or `Value` one JSON level is two protobuf levels, so a body that clears the scan can still reach the decoder's own recursion limit of 100, from 51 levels of nesting. That refusal is told as `TooDeepToHold` (the JSON nests deeper than the message can hold), not as a body that is not JSON; the 64 of the scan is unchanged.
