# 1070. A raw enum is written on an element of a list and a value of a map, a map's keys are keys, and a field is found by either of its names

- Status: Accepted. Amends [1066](1066-a-scenario-writes-an-enum-number-the-proto-does-not-name-as-raw-enum-and-a-field-it-leaves-unset-as-unset.md).
- Date: 2026-12-21

## Context

[1066](1066-a-scenario-writes-an-enum-number-the-proto-does-not-name-as-raw-enum-and-a-field-it-leaves-unset-as-unset.md) refused both forms inside a repeated field or a map and said "no decoded enum needs it". That is false: `AttemptState.State` exists only inside the repeated `HeartbeatAck.attempts`, and `Outcome.code` and `executed` also appear in the repeated `branches` of `Final` and `CallStatus`. A forbidden frame per decoded enum cannot be written under that restriction. The resolver also walked a message by proto name only, where the reader looks a field up by its JSON name first and its proto name second (prost-reflect 0.16.5, read in the locked source), and it inspected the keys of a map, though a map's keys (`Invocation.metadata`, `Identity.labels`) are arbitrary strings.

## Decision

- `$raw_enum` is written on an element of a repeated field and on a value of a map, at any depth, and the refusals of a raw enum and of a bare number apply there with the path of the element (`attempts[0].state`, `final.branches[1].outcome.code`, `labels[env]`). On a whole repeated field it is refused: `` `path` is repeated: `$raw_enum` is written on one element of it, not on the field ``.
- A map's keys are never forms: a key spelt `$unset` or `$raw_enum` is a key, and only the values are resolved. A map member is never read as a form, whatever its keys.
- A field is found by its JSON name or its proto name, as the reader does, so that `rejectReason: {$raw_enum: 3}` is refused as a named number at load and not as an unwritable frame at send; the path in an error is the name the scenario wrote.
- A message of the proto is resolved the same way whether it stands alone, in a list or as a map value; no message is left to the reader.

## Consequences

A scenario can play a forbidden frame for each enum the SDKs decode, wherever the proto places it. Tests exist at each position: element of a list, value of a map, the message inside a map value, the second element of a list, a key spelt like a form.
