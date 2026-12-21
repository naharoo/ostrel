# 1075. An executed or a reject reason the SDK cannot name is reported as unspecified and never as another value

- Status: Accepted
- Date: 2026-12-21

## Context

[Spec section 12.5](../spec/12-outcomes.md) already decides `Executed`: a node that keeps the section never sends `EXECUTED_UNSPECIFIED` in a `Final`, and an SDK reports the zero and a value its version does not know as `EXECUTED_UNSPECIFIED`, **neither as UNKNOWN**: UNSPECIFIED is the absence of an answer, UNKNOWN is the node answering that the handler may have run, and only that answer says an at-most-once call must not be repeated. An SDK that folds the two makes a claim on the node's behalf and turns a call the caller could have repeated into one it believes it cannot. `RejectReason` is the same kind of field: it qualifies `REJECTED`, and zero is legitimate on any other code.

## Decision

In every `Outcome` the SDK reads, in every position of [1073](1073-every-enum-an-sdk-decodes-at-runtime-has-one-reading-of-a-number-it-cannot-name-and-of-zero-decided-from-the-spec-and-asserted-by-a-scenario-on-all-four-ports.md):

- `executed`: zero and a number that names no value are reported as `UNSPECIFIED`. They are never `UNKNOWN`, never `NO`, never `YES`. The call's code and everything else of the outcome are read as sent; `UNSPECIFIED` does not make the outcome a violation, because a code that was readable was decided. A repeat by the SDK itself, where its rules read `executed`, treats `UNSPECIFIED` as it treats the absence of a proof that the handler did not run: no repeat.
- `reject_reason`: zero and a number that names no reason are reported as the SDK's `UNSPECIFIED`, never as a named reason, on `REJECTED` and on every other code.

The call is not changed by either: `UNAVAILABLE` with `executed` 99 ends `UNAVAILABLE`, executed `UNSPECIFIED`.

## Consequences

A caller may tell "the node said the handler may have run" from "the node said nothing", which is the difference between a call it must not repeat and one it may. The drivers render the SDK's `UNSPECIFIED` as `UNSPECIFIED`.

## Alternatives considered

- *Read the absence as `UNKNOWN` as the safe side.* Refused by the spec itself, which writes the reason down; it is a claim the node did not make and it removes the information a caller needs.
