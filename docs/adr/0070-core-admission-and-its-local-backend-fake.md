# 0070. Core admission: its local Backend fake and the choices the spec leaves open

- Status: Proposed
- Date: 2026-12-03

## Context

The core owns the call lifecycle: the admission pipeline of [§11.1](../spec/11-call-lifecycle.md), the policy snapshot of [§10.2](../spec/10-op-policy.md), the caller
tightening of [§10.3](../spec/10-op-policy.md) and the retry budget of [§19.5](../spec/19-backend-abstraction.md). The core may not depend on a Backend adapter, not even as a
dev-dependency: `ostrel-registry` has the same rule and tests itself against a local fake of the Backend port
([ADR 0068](../0068-contract-push-pipeline-revisions-and-schema-validation.md)). The dependency rules name no
dev-dependency for `ostrel-core`, so the core's unit tests need a fake of their own.

Four points of the admission are not settled by the spec:

- [§19.5](../spec/19-backend-abstraction.md) says a failed `admit` ends the call `UNAVAILABLE` "only if the last error is `NotExecuted`", while [§11.1](../spec/11-call-lifecycle.md)
  ends it `UNAVAILABLE` only when the adapter can prove "the request was never executed". With several tries, the
  two differ: a first try that may have run and a last try that did not is `UNAVAILABLE` under the first reading
  and `BACKEND_AMBIGUOUS` under the second.
- An op whose options do not read is INVALID, and the registry holds no Op Policy for it, so the core cannot know
  which visibility labels it exposes. Step 3 of [§11.1](../spec/11-call-lifecycle.md) refuses an op that is not exposed on the Listener before it
  refuses an op that is INVALID, so that the refusal of an invisible op does not reveal that it exists.
- The retry budget of [§19.5](../spec/19-backend-abstraction.md) is "max 3 tries within `3 × backend.redis.command_timeout`, capped by the call
  deadline". The core holds the call, not the Backend's configuration.
- [§14.3](../spec/14-idempotency-dedup.md) computes the dedup scope of a non-idempotent op with the default expression, while [§10.1](../spec/10-op-policy.md) lets a contract
  set `idempotency.scope` for every op.

## Decision

**The core is tested against a local fake of the Backend port**, by maintainer decision, as the registry is. The
fake implements what admission needs: `now` from its own `ManualClock`, the contract reads (`contracts`,
`revision`) over the revisions a test stores, and `admit` with the replay and conflict rules of the conformance
suite (F17, F72, F115). Scripted replies make the next `admit` calls fail as a network does. The fake records
every method it receives, so a test can assert what the admission wrote and what it did not. Every other method
fails loudly. The fake can drift from the real Backends; the conformance suite is what keeps those honest.

**`UNAVAILABLE` needs every try to have proved that it never ran.** A try that may have run leaves the call
`INTERNAL/BACKEND_AMBIGUOUS` with its call id, so that the caller can attach. This is the stricter reading of
[§19.5](../spec/19-backend-abstraction.md) and the one [§11.1](../spec/11-call-lifecycle.md) states: the call may exist, and a caller told `UNAVAILABLE` would not attach to it.

**An op whose options do not read exposes the built-in default label.** The core can then tell an op that is not
exposed on the Listener (`NOT_FOUND`) from one that is exposed and INVALID (`POLICY_INVALID`). An op that no
Listener can serve never gets further, whatever its labels.

**The admission retries three times, capped by the call deadline.** The `3 × backend.redis.command_timeout`
window comes from the configuration, which the composition root reads; until it passes the budget in, the call
deadline is the only cap the core has.

**The scope of a non-idempotent op is the default expression**, as [§14.3](../spec/14-idempotency-dedup.md) says, whatever `idempotency.scope` the
op's policy carries. The expression of an idempotent op is the op's own.

**The core compiles the op's rules when it evaluates them.** The registry chooses the rule and its source layer
([ADR 0062](../0062-authorization-decisions-and-tenant-resolution.md)); the core compiles a rule that a contract
supplied against the op's request type and evaluates it, and uses the compiled default of the cluster for a rule
that the built-in or cluster layer supplied.

## Consequences

- The core's unit tests do not need a Backend adapter, and the dependency rules stay as they are.
- The fake is test infrastructure that the core's tests own; it needs no conformance run of its own, and a drift
  between it and the real Backends shows up as a failing conformance test of the adapters, not of the core.
- A call whose first try may have run is never reported as `UNAVAILABLE`, so the caller keeps the call id and can
  attach; the cost is that a Backend that is down ends such calls `INTERNAL` rather than `UNAVAILABLE`.
- An op with unreadable options is invisible on every Listener but the one that serves the built-in default label.
- The retry budget of the composition root narrows the core's budget once the configuration reaches it.
- The core evaluates the rules of every call, so a rule that no longer compiles makes the op INVALID rather than
  the call: the core refuses the call with `POLICY_INVALID` when the rule does not compile under the current
  configuration.

## Alternatives considered

- **Letting `ostrel-core` dev-depend on `ostrel-backend-memory`.** Rejected: the dependency rules name no
  dev-dependency for the core, and changing them is the maintainer's decision. The registry faced the same
  constraint and kept its fake.
- **Ending a call `UNAVAILABLE` when only the last try proved that it did not run.** Rejected: the call may exist
  from an earlier try, and the caller would not learn its call id.
- **Letting the composition root pass the whole retry budget to the core.** Rejected for now: the core's budget is
  three tries within the call deadline, and the configuration's window narrows it when the composition root reads
  the Backend's configuration.
