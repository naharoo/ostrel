# 1066. A scenario writes an enum number the proto does not name as `$raw_enum`, and a field it leaves unset as `$unset`

- Status: Accepted. Amended by [1069](1069-a-bare-number-on-an-enum-field-is-refused-so-that-raw-enum-is-the-only-way-a-scenario-writes-a-number-the-proto-does-not-name.md), [1070](1070-a-raw-enum-is-written-on-an-element-of-a-list-and-a-value-of-a-map-a-map-s-keys-are-keys-and-a-field-is-found-by-either-of-its-names.md), [1071](1071-unset-is-accepted-only-where-a-field-has-presence-and-states-the-intent-of-leaving-the-field-out.md)
- Date: 2026-12-21

## Context

A scenario that drives a node the spec forbids has to send what no conformant node sends: an enum number outside the SDK's version of the enum, and a field a conformant node always sets, left unset. The frames of a scenario are the protobuf JSON mapping, which names enum values by the proto's names, so neither could be written. Writing nothing for a field already leaves it unset, which a reader cannot tell from a field the author forgot.

## Decision

A frame in a `send` step may carry two forms in place of a field's value:

- `{$raw_enum: N}` on a singular enum field writes the whole number `N` of 32 bits (negative included) as the field's value.
- `{$unset: true}` on a singular field removes it from the frame: a message field is then absent where `{}` would be present, and a member of a oneof leaves the oneof unset.

Both are explicit and ugly on purpose, so that a conformant scenario cannot drift into them. They are refused, with the path of the field in the error, when:

- `$raw_enum` is on a field that is no enum;
- `$raw_enum` names a number the enum names: the scenario writes the name. A raw form for a named value would let a scenario bypass the readable form, and zero is refused while the enum names zero (`OUTCOME_CODE_UNSPECIFIED`), so a scenario that means the zero value says its name;
- `$raw_enum` is not one whole number that fits 32 bits, or has another key beside it; `$unset` is not `true`, or has another key beside it;
- either form is inside a repeated field or a map, where a position, not a field, would be meant.

An unknown field next to or under a form stays refused as an unknown field, as every frame refuses one.

## Consequences

A scenario can say exactly what a forbidden node sends, and the runner writes it as asked. Zero cannot be sent as a raw number; where the proto names zero the name is the way, and an enum whose zero were unnamed would need this decision again (proto3 has no such enum). A number written inside a list is not expressible; no decoded enum needs it.

## Alternatives considered

- A raw number accepted for named values too: refused, because the readable form would stop being the only form for a value the proto names.
- Raw forms as separate step fields next to `frame`: refused, because the frame would then be written in two places.
