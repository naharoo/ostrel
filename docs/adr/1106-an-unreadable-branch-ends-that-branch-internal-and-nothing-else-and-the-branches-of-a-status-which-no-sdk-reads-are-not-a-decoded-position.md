# 1106. An unreadable branch ends that branch INTERNAL and nothing else, and the branches of a status, which no SDK reads, are not a decoded position

- Status: Accepted. Amends [1073](1073-every-enum-an-sdk-decodes-at-runtime-has-one-reading-of-a-number-it-cannot-name-and-of-zero-decided-from-the-spec-and-asserted-by-a-scenario-on-all-four-ports.md), [1074](1074-an-outcome-code-or-a-call-state-the-sdk-cannot-name-is-a-protocol-violation-of-the-frame-that-carries-it-wherever-the-frame-is-read.md) and [1079](1079-a-status-whose-outcome-or-branch-the-sdk-cannot-read-is-a-snapshot-of-a-call-that-ended-internal-with-the-execution-unknown-and-a-status-whose-state-it-cannot-read-is-refused.md).
- Date: 2026-12-21

## Context

[1074](1074-an-outcome-code-or-a-call-state-the-sdk-cannot-name-is-a-protocol-violation-of-the-frame-that-carries-it-wherever-the-frame-is-read.md) decided that a branch whose outcome code cannot be read ends the whole broadcast `INTERNAL`, and [1079](1079-a-status-whose-outcome-or-branch-the-sdk-cannot-read-is-a-snapshot-of-a-call-that-ended-internal-with-the-execution-unknown-and-a-status-whose-state-it-cannot-read-is-refused.md) that the same in a status makes the status's completion `INTERNAL`. Both are larger than the rule [1073](1073-every-enum-an-sdk-decodes-at-runtime-has-one-reading-of-a-number-it-cannot-name-and-of-zero-decided-from-the-spec-and-asserted-by-a-scenario-on-all-four-ports.md) states for a violation: as small as the SDK can make it without guessing. A branch is read as the end of one group's call: its completion stands alone, the other branches are readable, and the outcome of the call is what the node said of the call. The second also decides a position no SDK decodes: a snapshot carries the state and the completion of a call, never its branches, so nothing in it can say a branch ended any way, and a code in a branch of a status reaches no value an SDK reports. Both decisions were drafted before the code of the SDKs was read and are corrected here before any SDK was changed, from the rule and not from what the SDKs do: the first run of the scenarios only showed that the drafts contradicted it.

## Decision

- A branch of `Final.branches`, and a branch received before the `Final`, whose outcome code names none or is `OUTCOME_CODE_UNSPECIFIED`: that branch's completion is the failure `INTERNAL` with the execution `UNKNOWN`, as for a `Final`; the other branches, and the outcome of the call as the node sent it, are unchanged. A branch with no outcome at all stays a violation of the call.
- `CallStatus.branches` is not a decoded position: no SDK reads the outcome of a branch of a status. The table of [1073](1073-every-enum-an-sdk-decodes-at-runtime-has-one-reading-of-a-number-it-cannot-name-and-of-zero-decided-from-the-spec-and-asserted-by-a-scenario-on-all-four-ports.md) lists it by mistake and no scenario is owed. An SDK that begins to report the branches of a status reads them as the branches of a `Final` and gets its scenario then.

## Consequences

A caller that reads a broadcast sees which branch could not be read and keeps the others. `INTERNAL` with `UNKNOWN` on a branch forbids repeating that branch's call.
