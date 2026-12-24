# 1315. Time is one SQL function whose body the build chooses

- Status: Accepted
- Date: 2026-12-24

## Context

Every function compares against Backend time, which is the database's, and the conformance suite moves a clock it
controls. A function that took a node's time as an argument in every build would let a node name the time.

## Decision

Functions call `backend_now()`. `migrate` installs the body of the Backend's time source: the database's
`now()` in microseconds (`STABLE`: the start of the transaction, one instant for the whole of it, a row at a time too), or, for a Backend a `test-clock` build made with an injected clock, a read of the
transaction-local setting `ostrel.test_now`, which the adapter sets with `set_config(…, true)` before each call. A
build without the feature has no such body and no such setting to read. The setting ends with its transaction, so it
is no session state behind a pooler.

## Consequences

A schema migrated by a Backend with an injected clock holds the injected body and is for tests only. A function's time
is therefore the start of its transaction, and the adapter runs one function in each, so every comparison in it is
against one instant. A function that waited for a lock decides as of its start, not as of the wait's end: the
places where that could let two transitions disagree about the order they took effect in (a renewal against a
deletion) lock what they judge before judging it instead of reading a later time. The injected body is `STABLE`
too; it reads the absolute reading of the injected clock that the adapter set for the transaction, not an offset.
Amended in the review of the fifth stage, which found the body reading `clock_timestamp()`, which moves while a
transaction runs, so that a function's `WHERE` could see a different instant in each row.
