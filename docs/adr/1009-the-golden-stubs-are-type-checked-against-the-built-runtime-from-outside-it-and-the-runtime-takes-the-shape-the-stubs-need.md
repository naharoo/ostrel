# 1009. The golden stubs are type-checked against the built runtime from outside it, and the runtime takes the shape the stubs need

- Status: Accepted
- Date: 2026-12-19

## Context

ADR 0952 and 0955 make a stub a value the runtime serves, and the runtime owes the stubs a fixed surface. A stub that type-checked against a stand-in surface can still disagree with the runtime.

## Decision

`npm run check:golden` (part of `ready` of the TypeScript workspace) generates the protobuf-es messages of the shared contracts, copies the two golden stubs of `ostrel-codegen` and its usage check beside them, and compiles them with `tsc` against the built `@naharoo/ostrel-sdk` as a separate package, then runs a stub through a real client against a scripted gateway. The disagreements the check found were resolved on the runtime's side, since the stubs are normative: a handler answers `void` (the one lint exception, with its reason), and the caller methods of the streaming shapes take ordinary parameters, because a tuple-rest signature gave inference a second candidate for the request type and widened it to `Message`. Mutations are checked: a widened `boolean` no longer giving the union fails four errors, a changed admitted range fails the build and the check.

The surface of the stub's `OstrelFailure` has no `quotaLimit`; the runtime has it. The difference is additive, the check accepts it, and it is reported.

## Consequences

A change to the generated shape or to the runtime's surface fails the gate before a user sees it.
