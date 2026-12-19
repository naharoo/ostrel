# 0912. The TypeScript caller returns the declared-error union by default and throws only when asked

- Status: Accepted
- Date: 2026-12-19

## Context

[Spec §30.5](../spec/30-sdks-codegen.md) says a TypeScript call "returns a discriminated union or throws `OstrelCallError` [SD: returns a `Result`-like union by default, `throwOnError` option]". The default and the option are marked as a spec default, and a port has to choose before it writes a stub.

## Decision

A generated TypeScript client method resolves to a **discriminated union** by default: the response, a declared error of the op (its typed error, its message, whether it is retryable and whether the op executed) or the failure Ostrel reports (its code, `executed`, reject reason and detail code). A caller who wants exceptions passes `throwOnError: true` (per call or on the client), and the call then rejects with `OstrelCallError`, which carries the same outcome. The default is the union because a declared error is an expected result of an op, and TypeScript's exhaustive checks make an unhandled declared error a compile error.

## Consequences

A TypeScript caller handles outcomes as values and is told by the compiler when a declared error is added. An exception is one flag away.
