# 1005. `throwOnError` types a call by the literal type of the flag, and a widened boolean gives the union

- Status: Accepted
- Date: 2026-12-19

## Context

A call answers the result (`{ ok, value | failure }`) or the response and throws the failure. The type of the answer must follow the option, including for options a caller builds apart from the call.

## Decision

`Outcome<O, R, E>` answers the response where `O` has `throwOnError: true`, the result where it is `false` or absent, and the union where it is a widened `boolean`. A plain `const opts = { throwOnError: true }` widens to `boolean`, so it gives the union: the caller is told the truth, that the call may throw and may answer a result. `as const` or a literal at the call site gives the response. The same applies to `start` (a handle or a result) and `attach`.

The check lives outside the package (`sdks/ts/checks/surface_check.ts`), compiled against the built runtime: each case is an `Equal` and each wrong direction a `@ts-expect-error`, so the check fails if one stops being an error. No cast is used. Changing the conditional type to give the result for a widened boolean fails the check.

## Consequences

A caller who wants the plain response writes the flag where the compiler can see it. The union is the price of an honest type for a flag the compiler cannot see.
