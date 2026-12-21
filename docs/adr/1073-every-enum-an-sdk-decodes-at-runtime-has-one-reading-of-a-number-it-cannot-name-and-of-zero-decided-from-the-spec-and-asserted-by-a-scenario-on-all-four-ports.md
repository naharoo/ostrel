# 1073. Every enum an SDK decodes at runtime has one reading of a number it cannot name and of zero, decided from the spec and asserted by a scenario on all four ports

- Status: Accepted. Amended by [1106](1106-an-unreadable-branch-ends-that-branch-internal-and-nothing-else-and-the-branches-of-a-status-which-no-sdk-reads-are-not-a-decoded-position.md)
- Date: 2026-12-21

## Context

The conformance suite played 125 scenarios on four ports before any scenario wrote an enum number a conformant node never sends, so where the ports read such a number differently the suite agreed with itself. The writing is now possible ([1066](1066-a-scenario-writes-an-enum-number-the-proto-does-not-name-as-raw-enum-and-a-field-it-leaves-unset-as-unset.md) to [1072](1072-the-load-refuses-what-the-send-refuses-a-reply-a-raw-invoke-and-an-unknown-field-are-checked-and-a-token-body-takes-no-form.md)). What each port must do on reading one is decided here, from the spec and the cost of a wrong reading; where a port differs the port is wrong until the spec says otherwise. That order held for the readings of [1075](1075-an-executed-or-a-reject-reason-the-sdk-cannot-name-is-reported-as-unspecified-and-never-as-another-value.md), [1076](1076-an-invocation-whose-exchange-pattern-is-unspecified-or-unknown-fails-that-attempt-and-a-heartbeat-ack-attempt-state-the-sdk-cannot-name-ends-the-session.md) and [1077](1077-an-sdk-status-a-register-refusal-reason-and-a-stream-end-code-the-sdk-cannot-name-never-change-what-the-responder-does.md) and for the exchange pattern, where the ports were changed. It did **not** hold for two readings: the outcome of a status and an unreadable branch were decided as 1074 drafted them, the first run showed all four ports reading otherwise, and the decision was then changed to what the ports do ([1079](1079-a-status-whose-outcome-or-branch-the-sdk-cannot-read-is-a-snapshot-of-a-call-that-ended-internal-with-the-execution-unknown-and-a-status-whose-state-it-cannot-read-is-refused.md), [1106](1106-an-unreadable-branch-ends-that-branch-internal-and-nothing-else-and-the-branches-of-a-status-which-no-sdk-reads-are-not-a-decoded-position.md)). Those two records say so and justify the reading from the spec afterwards; the agreement of four ports is evidence of a reading and weak evidence.

Two inputs are forbidden to a conformant node in every enum: a number the proto does not name (a newer node's value, or noise), and zero, which proto3 cannot tell from an absent field ([1071](1071-unset-is-accepted-only-where-a-field-has-presence-and-states-the-intent-of-leaving-the-field-out.md)).

## Decision

**The enums an SDK decodes at runtime**, found by reading where each port's frame readers and the conformance drivers turn a wire number into a value:

| Enum | Where a node's frame carries it | Read by |
|---|---|---|
| `OutcomeCode` | `Outcome.code` in `Final.outcome`, in each `Final.branches`, in `CallStatus.outcome`, in each `CallStatus.branches`, and in `StreamEnd.outcome` | the caller side, and the responder side for `StreamEnd` |
| `Executed` | `Outcome.executed`, in the same places | the caller side |
| `RejectReason` | `Outcome.reject_reason` in the same places, and `RegisterFailed.reason` | the caller side, the responder side |
| `CallState` | `CallStatus.state` | the caller side |
| `ExchangePattern` | `Invocation.exchange_pattern` | the responder side |
| `AttemptState.State` | each element of `HeartbeatAck.attempts` | the responder side |
| `SdkStatus` | `Welcome.sdk_status` | the responder side |

**Excluded, with the reason.** `Dispatch`, `Delivery`, `Jitter`, `RetryOn`, `JsonUnknownFields` and the nested `Mode`, `Policy`, `Kind` of `proto/ostrel/options.proto` are contract options: only the code generator and the node read them, from a descriptor a person wrote, and no runtime of any SDK decodes one from a frame (no SDK source outside generated code names `options_pb2`, `Delivery` or `Dispatch`). `KeyProviderKind` is an internal record of the node and reaches no SDK. `ExchangePattern` in the contract descriptor is read by the code generator and the node; the SDK reads it only from an `Invocation`. No enum outside this list is decoded; one that becomes decoded joins the list and gets its scenario.

**The three readings.** Each enum falls in one of three classes by what a wrong reading costs:

1. *A value the caller or responder acts on* (`OutcomeCode`, `CallState`, `AttemptState.State`, `ExchangePattern`): a number that names none, and zero, is a protocol violation. It is never mapped to a value, because any value it could be mapped to makes a claim the node did not make: `OK` is a success, a terminal `CallState` ends a wait, a stream pattern read as unary drops the items. The violation is as small as the SDK can make it without guessing: a call (`INTERNAL`, execution `UNKNOWN`), the status command, a session, an attempt. See [1074](1074-an-outcome-code-or-a-call-state-the-sdk-cannot-name-is-a-protocol-violation-of-the-frame-that-carries-it-wherever-the-frame-is-read.md), [1076](1076-an-invocation-whose-exchange-pattern-is-unspecified-or-unknown-fails-that-attempt-and-a-heartbeat-ack-attempt-state-the-sdk-cannot-name-ends-the-session.md).
2. *A qualifier of an outcome the SDK already decided* (`Executed`, `RejectReason`): the SDK reports its own `UNSPECIFIED`, and it is never read as another value. See [1075](1075-an-executed-or-a-reject-reason-the-sdk-cannot-name-is-reported-as-unspecified-and-never-as-another-value.md).
3. *Information that changes no delivery, safety or security guarantee* (`SdkStatus`, `RegisterFailed.reason`, the code of a `StreamEnd`): the SDK proceeds as a node that said nothing would be read. See [1077](1077-an-sdk-status-a-register-refusal-reason-and-a-stream-end-code-the-sdk-cannot-name-never-change-what-the-responder-does.md).

Where the four ports may differ is decided in [1078](1078-the-four-ports-differ-in-how-they-spell-an-enum-and-in-nothing-they-do-on-reading-one.md).

## Consequences

Every decoded enum has at least one scenario that writes a forbidden number or zero and asserts the reading, in the position where the enum lives, and a port that reads it differently fails that scenario. The register row for the forbidden node is closed by them.

## Alternatives considered

- *Derive each reading from what the ports do today.* Refused: it promotes an accident to a rule, which is how a divergence in a delivery guarantee survived.
- *One reading for every enum.* Refused: a violation for a qualifier would end calls that were decided, and a silent `UNSPECIFIED` for an outcome code would make a claim.
