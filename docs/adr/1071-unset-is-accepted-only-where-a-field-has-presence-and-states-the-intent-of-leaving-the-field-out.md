# 1071. `$unset` is accepted only where a field has presence, and states the intent of leaving the field out

- Status: Accepted. Amends [1066](1066-a-scenario-writes-an-enum-number-the-proto-does-not-name-as-raw-enum-and-a-field-it-leaves-unset-as-unset.md) and [1067](1067-the-conformance-frame-vocabulary-has-no-raw-field-number-and-wire-type-escape-hatch.md).
- Date: 2026-12-21

## Context

[1066](1066-a-scenario-writes-an-enum-number-the-proto-does-not-name-as-raw-enum-and-a-field-it-leaves-unset-as-unset.md) let `{$unset: true}` remove any singular field and the README said the field then reads back as `$absent`. Neither holds. For a singular field with no presence (a scalar or an enum without `optional`) `{$unset: true}`, the `*_UNSPECIFIED` name and leaving the key out all encode the same bytes, and the runner reads a frame back with every default field present, so such a field reads back as its default and never as `$absent`. The form changed nothing on the wire there. Where a field has presence it is also the same as leaving the key out: the removal is the whole effect.

## Decision

`{$unset: true}` is accepted only on a field with explicit presence: a message field, a member of a oneof, a proto3 `optional` scalar (`Progress.percent`, `CallHeader.payload`). On any other field, a repeated field included, it is refused at load with `` `$unset` on `path`: a field with no presence is encoded the same unset as at its default, so write its default or leave the key out ``. On an element of a list or a value of a map it is refused: `` `$unset` on `path`: an element of a repeated field or a value of a map cannot be unset, leave it out ``. A malformed unset (not `true`, or with another key beside it) is refused as malformed first, wherever it stands.

Where it is accepted the form is equivalent to omitting the key and exists to state the intent: a message left unset is absent where `{}` is present, an optional scalar left unset differs from the same scalar set to its default (`percent: {$unset: true}` encodes `22 00`, `percent: 0` encodes `22 02 08 00`), and an unset oneof member leaves the oneof unset. The test of each of these asserts the bytes.

## Consequences

[1067](1067-the-conformance-frame-vocabulary-has-no-raw-field-number-and-wire-type-escape-hatch.md) listed "a field a conformant node always sets left unset" among what the forms express; that holds only for a field with presence, and for a field without it the way to say it is the default's name or value. The statement that an unset field reads back as `$absent` is withdrawn: only a field with presence does.
