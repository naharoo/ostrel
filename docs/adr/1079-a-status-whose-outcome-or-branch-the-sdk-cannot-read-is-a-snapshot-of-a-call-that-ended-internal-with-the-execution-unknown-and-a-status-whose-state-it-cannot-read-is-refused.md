# 1079. A status whose outcome or branch the SDK cannot read is a snapshot of a call that ended INTERNAL with the execution unknown, and a status whose state it cannot read is refused

- Status: Accepted. Amends [1074](1074-an-outcome-code-or-a-call-state-the-sdk-cannot-name-is-a-protocol-violation-of-the-frame-that-carries-it-wherever-the-frame-is-read.md); Amended by [1106](1106-an-unreadable-branch-ends-that-branch-internal-and-nothing-else-and-the-branches-of-a-status-which-no-sdk-reads-are-not-a-decoded-position.md)
- Date: 2026-12-21

## Context

[1074](1074-an-outcome-code-or-a-call-state-the-sdk-cannot-name-is-a-protocol-violation-of-the-frame-that-carries-it-wherever-the-frame-is-read.md) decided that a `CallStatus` whose outcome, or a branch of it, carries a code the SDK cannot name makes the `status` command refuse. That contradicts the rule [1073](1073-every-enum-an-sdk-decodes-at-runtime-has-one-reading-of-a-number-it-cannot-name-and-of-zero-decided-from-the-spec-and-asserted-by-a-scenario-on-all-four-ports.md) sets for every violation: it is as small as the SDK can make it without guessing. The state, the call id, the op, the deadline and the cancel request of such a status are readable and true; only how the call ended is not. Refusing the command throws them away, and leaves a caller that polls a call that has ended unable to learn that it has. The reading of 1074 for a `Final` (the call ends `INTERNAL` with the execution `UNKNOWN`, which forbids repeating an at-most-once call) applies unchanged to the outcome a status reports, because a status of a decided call carries a `Final`'s content. This was found on the first run of the scenarios that assert 1074, on which all four ports read the outcome of a status that way; it is adopted because it follows from 1073, and a reading that kept a worse behaviour only because the draft said it first would be a decision defended against its own rule.

## Decision

- `CallStatus.outcome` with a code that names none, or `OUTCOME_CODE_UNSPECIFIED`: the status is returned, with its state and the rest of what it says, and its completion is the failure `INTERNAL` with the execution `UNKNOWN`, as for a `Final`.
- A branch of `CallStatus.branches` whose outcome code names none, or is unspecified, whether or not the call's own outcome is readable: the same completion, `INTERNAL` with the execution `UNKNOWN`. A status lists branches only for a decided call, so a status whose branches cannot be read is read as a decided call whose end cannot be read.
- `CallStatus.state` is not changed: zero and a number that names no state refuse the command, because a snapshot cannot say where the call is without it.

## Consequences

A caller of `status` sees `COMPLETED` with a completion that forbids a repeat where it would have seen an error. The status scenarios assert the snapshot.
