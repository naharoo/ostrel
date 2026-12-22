# 1074. An outcome code or a call state the SDK cannot name is a protocol violation of the frame that carries it, wherever the frame is read

- Status: Accepted. Amended by [1079](1079-a-status-whose-outcome-or-branch-the-sdk-cannot-read-is-a-snapshot-of-a-call-that-ended-internal-with-the-execution-unknown-and-a-status-whose-state-it-cannot-read-is-refused.md); Amended by [1106](1106-an-unreadable-branch-ends-that-branch-internal-and-nothing-else-and-the-branches-of-a-status-which-no-sdk-reads-are-not-a-decoded-position.md)
- Date: 2026-12-21

## Context

`OutcomeCode` and `CallState` have no value for "the node said nothing readable" in the SDK's own enums ([0216](0216-the-sdk-names-no-tonic-type-and-says-which-of-its-enums-may-grow.md)). The spec's contract is that a call ends with an outcome ([12](../spec/12-outcomes.md)) and that a status states where a call is ([23](../spec/23-edge-grpc.md)). A code this SDK cannot name might be a success a newer node reports, a refusal, or noise; no reading but "the frame is broken" refrains from claiming one of them. A state it cannot name might be terminal or not, and a caller waiting on it must not be told it ended.

## Decision

A number that names no `OutcomeCode`, and `OUTCOME_CODE_UNSPECIFIED`, in an `Outcome` the SDK reads to end a call or to describe a call, is a protocol violation of that frame, in every position the outcome occurs:

- `Final.outcome`: the call ends `INTERNAL` with the execution `UNKNOWN`, as a call ends on any broken frame; the code is never `OK` and never the code of a failure the node chose.
- an element of `Final.branches`, and an element of `CallStatus.branches`: a branch whose outcome cannot be read is a broken frame; the call ends as for `Final.outcome` (the call's own outcome, if it is itself readable, is not reported, because the branch result a caller is promised cannot be made).
- `CallStatus.outcome`: the `status` command is refused as a protocol violation (the same as for an unreadable state).

A number that names no `CallState`, and `CALL_STATE_UNSPECIFIED`, in `CallStatus.state` is a protocol violation: the `status` command is refused and no snapshot is returned. A negative number is a number like any other.

## Consequences

`INTERNAL` with `UNKNOWN` is the reading a caller already has for every protocol violation; it forbids repeating an at-most-once call, the safe side. A newer node that adds an outcome code makes an older SDK fail the call visibly instead of reporting it as something it is not; that is accepted, as no node is deployed and the vocabulary is closed by the spec's catalogue.

## Alternatives considered

- *Map an unknown code to `INTERNAL` as a failure the node chose.* Refused: the caller could not tell the node's `INTERNAL` from the SDK's inability to read, and the `executed` the node sent would be reported as its claim.
- *Surface the raw number to the application.* Refused: the SDK's outcome enums carry no raw number in any port, and adding one to every public enum to serve a case no conformant node produces widens four public APIs.
