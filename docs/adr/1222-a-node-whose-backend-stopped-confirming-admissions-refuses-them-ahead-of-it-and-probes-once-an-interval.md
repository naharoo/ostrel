# 1222. A node whose Backend stopped confirming admissions refuses them ahead of it and probes once an interval

- Status: Accepted
- Date: 2026-12-23

## Context

When a Backend is saturated, its admissions end in a timeout or a lost connection after the command was sent: they are unconfirmed (`BackendError::Ambiguous`, [§19.5](../spec/19-backend-abstraction.md)). Every new admission then spends its whole budget, up to its tries times `backend.redis.command_timeout`, against the Backend before it is refused `INTERNAL/BACKEND_AMBIGUOUS` ([ADR 0114](0114-the-node-retries-an-admission-as-the-calls-retry-rule-says-where-the-policy-retries-throttled-or-unavailable.md), [ADR 1220](1220-an-admission-the-backend-did-not-confirm-is-counted-and-the-admissions-refused-for-the-backend-are-said-once-in-an-interval.md)). The node keeps the load on a Backend that cannot answer it, and the callers wait seconds to be told no.

The spec leaves what a node does while its Backend does not confirm admissions to the node [SD]. The maintainer deferred the design to the orchestrator of the milestone (2026-12-23), which decided it as below.

## Decision

- **One state per node**, shared by every admission of the node (not per op, not per request): `BackendConfirmation`, held by the admission pipeline as the refusal log is, and handed to it by the node. A pipeline given none holds nothing back.
- **It opens after `UNCONFIRMED_ATTEMPTS_TO_OPEN` (3) consecutive admission attempts whose result the Backend did not confirm.** An attempt is counted, not a request: a request with three tries that all go unconfirmed opens it. Unconfirmed is `BackendError::Ambiguous`, which the adapter gives when its own `command_timeout` ran out or the connection was lost after the command was sent, and `BackendError::Internal`. Any attempt the Backend answered, a success or a refusal (`Throttled`, a dedup answer, `Conflict`, `Invalid`), resets the count and closes the state. An attempt that provably did not run (`NotExecuted`), an attempt the node itself refused (a quota share it cannot enforce) and an attempt the caller's own deadline ended before the Backend answered neither count, reset nor close: a caller in a hurry says nothing of the Backend, and a slow Backend is told by the adapter's command timeout.
- **While open, one arriving admission per `PROBE_INTERVAL` (1 s) is sent to the Backend as the probe**, the interval measured on the node's monotonic clock, as the refusal log's is. The first admission after the state opened probes at once: the interval runs from a probe, never from the opening. The probe takes its slot when it arrives, atomically, so of admissions that race for it exactly one probes; an admission with less than `ADMIT_TRY_FLOOR` of its time left is refused and takes no slot, as a try it could not finish teaches nothing. Every attempt of any admission updates the state: a confirmed one closes it, an unconfirmed one leaves it open, and the next probe is an interval after the last probe was taken, not after the last attempt ended. What happens after the Backend admitted a call (the opening of a streaming call's channels, the dispatch) is no admission attempt: it neither counts toward opening the state nor closes it, although an opening the Backend did not confirm is still counted in `ostrel_unconfirmed_admissions_total` and said by the `WARN` of ADR 1220.
- **Every other admission while open is refused at once, before any Backend command**, `UNAVAILABLE` with `executed: NO` and `detail_code: BACKEND_NOT_CONFIRMING`. Its detail says the node refuses admissions ahead of the Backend because recent admissions went unconfirmed, and that it is probing. The refusal is issued before any attempt of that admission, so it is never ambiguous and writes nothing.
- A refusal ahead of the Backend uses no retry budget, is counted in `ostrel_calls_total` as every `UNAVAILABLE` admission is, is one of the refusals the rate-limited `WARN` of ADR 1220 says, and is not counted in `ostrel_unconfirmed_admissions_total`: it is not an unconfirmed admission. The node logs when the state opens and when it closes, at most one line in the interval of the refusal log, carrying how many changes it left unsaid, so a Backend that flaps does not write a line per change.
- While the state is closed, an admission reads one atomic flag and takes no lock and reads no clock; the lock is taken only while the flag says the node refuses, and by the attempts that move the state.
- No task, timer or recovery owner exists for the state: it is closed at the start, only attempts move it, and the traffic that arrives while it is open is its probe. With no traffic nothing is harmed by it staying open, and the first admission after any quiet is a probe.
- The threshold and the interval are constants, not configuration. Calls already admitted, their conversations and their attachments are untouched.

## Consequences

A saturated Backend is asked for one admission a second by each node instead of every admission of the node, and callers are refused in microseconds. The cost is that a node refuses admissions in the interval between two probes even when the Backend has recovered: at most one second after recovery, and the refusal is `UNAVAILABLE`, which every caller may retry whatever the delivery ([ADR 0033](0033-unavailable-retry-safe-for-at-most-once.md)).

A probe is a whole admission and keeps its own tries, so a failing probe still spends its budget against the Backend, once an interval.

Because `Internal` (the Backend replied with an error) counts as unconfirmed, a request that reliably triggers a script error could open the refusals for the whole node; this mirrors how the admission's own outcome treats `Internal` as `INTERNAL/BACKEND_AMBIGUOUS`, and is accepted.

The refusal carries no `retry_after`: the outcome has the field, but the spec sets it only for `THROTTLED`, `OVERLOADED` and `NO_RESPONDERS`, and no other `UNAVAILABLE` sets it. A hint of the time to the next probe slot is deferred until the spec gives `UNAVAILABLE` one.

An unconfirmed attempt of any op counts, so a Backend that is slow only for some admissions can open the state for the others. The three attempts must be consecutive: any confirmed attempt of any admission closes it.

## Alternatives considered

- **A state per op or per request.** Rejected: the Backend's saturation is not an op's, and a state per request protects nothing.
- **A background task that probes the Backend and closes the state.** Rejected: it adds a task and a failure mode (a stopped task would leave the state open for good) where the arriving traffic already is a probe.
- **Refusing with `INTERNAL/BACKEND_AMBIGUOUS`.** Rejected: a refusal before any command is provably not run, which is `UNAVAILABLE`, and a call id for attaching would be a lie.
