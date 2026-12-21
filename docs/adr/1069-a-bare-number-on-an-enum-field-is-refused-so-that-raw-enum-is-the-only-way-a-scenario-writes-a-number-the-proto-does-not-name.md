# 1069. A bare number on an enum field is refused, so that `$raw_enum` is the only way a scenario writes a number the proto does not name

- Status: Accepted. Amends [1066](1066-a-scenario-writes-an-enum-number-the-proto-does-not-name-as-raw-enum-and-a-field-it-leaves-unset-as-unset.md) and [1067](1067-the-conformance-frame-vocabulary-has-no-raw-field-number-and-wire-type-escape-hatch.md).
- Date: 2026-12-21

## Context

[1066](1066-a-scenario-writes-an-enum-number-the-proto-does-not-name-as-raw-enum-and-a-field-it-leaves-unset-as-unset.md) built `$raw_enum` on the premise that a scenario "cannot express a number the proto has no name for". That is untrue, and was before the form existed: an enum field holding a plain JSON number goes through the reader (prost-reflect, which takes an enum as a name or an integer) unchanged, and two scenarios already wrote one (`outcome: {code: 99}` and `state: 99`). So the form added no expressive power, and every refusal it carried (a named number, zero, a field that is no enum) was bypassed by the shorter spelling. The claim that a conformant scenario cannot drift into a forbidden frame was aspirational.

## Decision

The explicit spelling is the only way to write an enum value the proto does not name. A bare JSON number on an enum field, in any frame a scenario writes (a `send`, a `reply`, a client frame of a `raw_invoke`), is refused at load with the path of the field:

- where the enum names the number: `` `path` is `NAME` for N: write the name, a bare number is not accepted on an enum field ``. A number the proto names is refused too, zero included, because one rule without a special case is easier to hold than two;
- where it does not (a number beyond 32 bits included): `` `path` holds the bare number N: write `{$raw_enum: N}` for a number the enum does not name ``.

A string on an enum field must be a name the enum has, refused with the enum's name otherwise, so that `"99"` is not a way round; a string that starts with `$` is a capture the runner fills before it sends and is left alone. `$raw_enum` keeps its own refusals of [1066](1066-a-scenario-writes-an-enum-number-the-proto-does-not-name-as-raw-enum-and-a-field-it-leaves-unset-as-unset.md): a field that is no enum, a number the enum names, anything but one whole number of 32 bits, another key beside it.

The two scenarios that wrote `99` are rewritten to `{$raw_enum: 99}`. Their meaning is unchanged and they stay green on the Rust port. The tests assert the encoded bytes (a positive number as one varint, `-1` and the smallest 32-bit number as ten-byte varints), written out by hand, so a reader that shares the writer's library cannot agree with a wrong encoding.

## Consequences

The "Context" and "Consequences" of [1066](1066-a-scenario-writes-an-enum-number-the-proto-does-not-name-as-raw-enum-and-a-field-it-leaves-unset-as-unset.md) are corrected by this decision: unnamed numbers were always writable, and what the form buys is that the refusals cannot be bypassed and that the reader of a scenario sees at once where it leaves the proto's names. [1067](1067-the-conformance-frame-vocabulary-has-no-raw-field-number-and-wire-type-escape-hatch.md) said the forms express a "reserved number"; the proto has no reserved enum values, so the forms express any number the proto does not name. An enum an SDK decodes is now read by a scenario that says, in the one spelling, that it is forbidden. What the four ports are asserted to do on such a number remains the work of the later stages: the row of the register is about that reading, not about a missing vocabulary.

## Alternatives considered

- Keep the bare integer and withdraw the claim: refused; the point of the form is that a forbidden frame is written in a way that looks out of place, and a spelling that bypasses it makes every refusal decoration.
- Refuse a bare number only where the enum does not name it: refused; two spellings for a named value would be the special case this decision removes.
