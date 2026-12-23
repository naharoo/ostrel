# 1315. Time is one SQL function whose body the build chooses

- Status: Accepted
- Date: 2026-12-24

## Context

Every function compares against Backend time, which is the database's, and the conformance suite moves a clock it
controls. A function that took a node's time as an argument in every build would let a node name the time.

## Decision

Functions call `backend_now()`. `migrate` installs the body of the Backend's time source: the database's
`clock_timestamp()` in microseconds, or, for a Backend a `test-clock` build made with an injected clock, a read of the
transaction-local setting `ostrel.test_now`, which the adapter sets with `set_config(…, true)` before each call. A
build without the feature has no such body and no such setting to read. The setting ends with its transaction, so it
is no session state behind a pooler.

## Consequences

A schema migrated by a Backend with an injected clock holds the injected body and is for tests only. The time of one
function is read once, at its start, so every comparison in it is against one instant.
