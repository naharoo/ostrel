# 0079. The gRPC edge for responders: the Session, its identity and what a claim can carry

- Status: Accepted. Amended by [0123](0123-an-attempt-that-reports-no-progress-is-stopped-like-one-that-outlives-its-timeout-and-a-party-keeps-waiting-for-an-attempt-a-timer-stopped.md) and [0124](0124-a-claimed-invocation-carries-the-tenant-declared-errors-progress-interval-and-attempt-deadline-of-its-call.md) and [0134](0134-the-wire-changes-of-the-reliability-milestone-are-made-once.md) and [0135](0135-a-drain-is-answered-by-a-drained-frame-on-a-session-that-lists-drain_ack.md) and [0235](0235-the-initial-grant-has-a-byte-side-and-bytes-are-always-part-of-a-grant.md) and [0237](0237-a-node-reads-the-protocol-and-the-capabilities-of-its-clients-and-gates-only-streams.md)
- Date: 2026-12-04

## Context

[§18.1](../spec/18-responders.md) and [§23.3](../spec/23-edge-grpc.md) make `Gateway.Session` the one stream a
responder process holds to a node: it opens with a `Hello`, registers for the ops of a contract, grants
credits, takes invocations, reports results, heartbeats, re-authenticates and resumes after a reconnect.
`ostrel-core`'s `ResponderSessions` owns every rule of that ([ADR 0075](0075-core-responder-sessions-and-completion.md)),
and the listener holds none ([§3.4](../spec/03-architecture.md)), as the caller-facing half already does
([ADR 0078](0078-grpc-edge-for-callers.md)).

What is left are the places where the two normative documents do not meet:

- [§18.1](../spec/18-responders.md)'s `Hello` carries `sdk` and `sdk_version`, and
  [§23.1](../spec/23-edge-grpc.md) has every RPC carry `ostrel-sdk` metadata and the **support window**
  applied to it. Neither says what a node does when the two name different SDKs, and `Welcome.sdk_status`
  has to be answered from one of them.
- `SdkStatus` has `SUPPORTED` and `DEPRECATED` only, while `SdkSupport` also has an SDK this node cannot read.
- `Welcome.capabilities` negotiates the optional features of [§30.9](../spec/30-sdks-codegen.md), and nothing
  says which of them a release serves.
- [§23.2](../spec/23-edge-grpc.md)'s `Invocation` has twenty-two fields; the `Invocation` the Backend port
  answers a claim with ([§19.3](../spec/19-backend-abstraction.md)) carries eleven of them, and the rest are
  either outside the core loop or not in what a claim returns at all.
- `Heartbeat.regs` carries a `free_credits` per registration, which no requirement of
  [§18](../spec/18-responders.md) gives a meaning; [§18.5](../spec/18-responders.md) grants credits with
  `GrantInvocations` alone, and the core exposes only that.
- [§18.1](../spec/18-responders.md) answers a `Register` two ways and answers a `Deregister`, a
  `GrantInvocations` and a `Drain` with no frame at all, so what a node tells a responder whose frame it could
  not carry out is open.
- [§18.5](../spec/18-responders.md) claims invocations on three triggers — credits becoming available, a
  dispatch notification, and every `poll_interval` while credits last — and the core exposes no notification
  stream to a listener.
- [§18.1](../spec/18-responders.md) closes a Session whose token is not renewed by its expiry, without saying
  when a node notices.
- [§18.7](../spec/18-responders.md)'s progress requirements are outside the core loop, and nothing refused
  them: `check_supported_semantics` named eight features of a policy and not `progress_interval`, and
  [§9.6](../spec/09-registry.md)'s semantic rules only check its range.
- The `GoAway` of [§6.5](../spec/06-deployment-runtime.md) has a `reconnect_after` no requirement sets.

## Decision

**The `Hello` and the `ostrel-sdk` metadata must name the same SDK.** The metadata is what the support window
is applied to ([§23.1](../spec/23-edge-grpc.md)) and therefore what decides whether the Session runs; the
`Hello`'s own fields are what an operator would otherwise see. A responder that names one SDK in the metadata
and another in its `Hello` would present one identity to the gate and another to the operator, and could dodge
the window by naming a current release in the header and its real version in the frame. So the two must agree:
a `Hello` that names an SDK its metadata did not name, names no SDK this node can read, or names a different
one, is a protocol violation (`INVALID_ARGUMENT`). A `Hello` that names none at all leaves the metadata to
speak for it, which is [§23.1](../spec/23-edge-grpc.md)'s `[SD]` default for a missing header. The comparison
is between parsed SDKs, so a `-rc` or `+build` suffix agrees with the version it builds on, as
[ADR 0078](0078-grpc-edge-for-callers.md) already reads one.

**`Welcome.sdk_status` is `SDK_STATUS_UNSPECIFIED` for an SDK this node cannot read**, because the window was
not applied to it and the enum has no word for that. An SDK the window refuses closes the RPC with
`REJECTED/SDK_UNSUPPORTED`'s status before the `Hello` is read, which is what "unsupported → session closed"
means for a stream that has no outcome frame.

**`Welcome.capabilities` lists what this release's Session serves: `resume`, and nothing else.** `progress`,
`broadcast`, `streams`, `stream_bytes_credits` and `cancel_by_key` are the features of later milestones, and
`moved` and `attach` belong to a call stream rather than a Session. A capability is used only where both sides
list it, so a responder of a later release still works.

**`Hello.protocol` is not checked.** The RPC's own path names `ostrel.gateway.v1`, which is the protocol; a
second place to disagree about it would be a second answer to the same question.

**An `Invocation` carries what a claim carries, and leaves the rest unset.** `tenant`, `declared_errors`,
`request_type`, `response_type` and `attempt_deadline` are not in the port's `Invocation`, and
`progress_interval`, `initial_credits` and `stream` belong to progress requirements and streams, which the core
loop does not serve. The custom metadata and the identities travel as the encoded `CallMetadata` and
`ForwardBlob` the admission wrote, which the listener decodes and copies; a blob it cannot decode delivers no
invocation at all, and that attempt ends through its own lease as `RESPONDER_LOST`
([§18.3](../spec/18-responders.md)) — a node that cannot read a call's own data must not hand a handler half
of it.

**An op that asks its handlers for progress is refused by name, where the other eight are.**
`check_supported_semantics` refuses a policy with a `progress_interval` as `ProgressRequirement`, so a caller
gets `REJECTED/UNSUPPORTED` and a registration `RegisterFailed{UNSUPPORTED}` naming the op, exactly as an op
that waits for a responder or asks for retries does. Without it the value was accepted everywhere and
enforced nowhere: the Backend keeps the `Progress` expiry a claim creates, no node of this milestone reaps
that kind, the interval never reaches the responder, and a progress report it sent would reach nothing. A
watchdog an operator configured and that does not run is the silent default this project refuses by name
everywhere else, and refusing the op is what makes the listener's silence about progress honest.

**`Heartbeat.regs` is not applied.** Credits are node-local and additive, and `SessionRegistrations` is the one
place that says how many a registration has; taking a number off a heartbeat would give that two homes and let
a responder raise its own credits past the capacity its registration was accepted with. The heartbeat's
`progress` is likewise not recorded: the core's `rebind_attempts` has no progress parameter because
[§18.7](../spec/18-responders.md) is outside the core loop.

**A frame the protocol answers must be answered; one it does not need not be.** A `Register` the Backend
refused is neither `Registered` nor `RegisterFailed` — the reject reasons of
[§23.2](../spec/23-edge-grpc.md) describe a registration, not a node — so the Session is closed `INTERNAL` with
the generic detail and the responder resumes, which is [§18.2](../spec/18-responders.md)'s own recovery. A
`Deregister`, a `GrantInvocations` and a claim the node could not carry out have no answer frame, so they are
logged and the Session goes on; the leases converge without them. A registration the Session no longer holds is
logged rather than fatal, because a lease the Backend lost releases one under a responder that has not yet read
its `HeartbeatAck`.

**A `Drain` from the responder stops this Session's claims.** When to claim is the listener's own trigger, so
stopping is too; the credits stay where the core keeps them and the `Deregister` that follows removes them.

**The claim trigger is `housekeeping.poll_interval`**, the interval
[§18.5](../spec/18-responders.md) itself names, plus the grant that made the credits available. The
notification trigger needs an event stream no port exposes to a listener, and
[§3.4](../spec/03-architecture.md) already has every waiting component converge by polling, so its absence
costs latency and nothing else. The same cadence is when a Session's access token is checked, which bounds how
long one whose token ran out stays open by a poll interval even if its responder has gone quiet.

**One `UNAUTHENTICATED` message answers every way a Session stops being authenticated**, and which way it was
reaches the node's log alone. An expired token, one that does not validate and one of another Client are all
credentials, and naming what is wrong with a credential helps guessing at one — the rule `CallerAuthentication`
already follows. The attempts the Session claimed keep their leases, so their handlers run on and their results
reach another Session.

**A `GoAway` names no `reconnect_after`.** The responder is being sent to another node, which is ready now, so
a wait would only delay the capacity the cluster still has. Its reason is `DRAINING`, the same word the `Moved`
frame of a call stream carries.

**The listener writes the frames of a Session through one function.** `write` is the only place that says a
responder which stopped reading ends the Session, and the use cases are function fields
(`ResponderUseCases`) as the call lifecycle's are, so the listener holds neither the Backend nor the node's
configuration. Each of them takes the Session and gives it back: a registration is read and written across a
Backend read, and the conversation that serves the Session is its only owner.

**`ostrel-core` re-exports the Backend types the responder use cases carry**: `Invocation`, `AttemptState`,
`LeaseState`, `SessionId`, `RevisionNumber` and `BackendError`, as [ADR 0078](0078-grpc-edge-for-callers.md)
decided for the call lifecycle.

## Consequences

- M1-34 binds eleven responder use cases and two values: `terms` from `ResponderSessions::terms`, the Session
  id it chooses for each Session, and `claim_interval` from `housekeeping.poll_interval`.
- A responder of an SDK whose `Hello` and metadata disagree cannot open a Session at all, which is stricter
  than either document alone and is the point: the disagreement is unrepresentable rather than resolved.
- Responders receive no `declared_errors` in M1, so an SDK cannot refuse an undeclared error locally; the node
  still refuses it, as `UNDECLARED_ERROR` ([§12.4](../spec/12-outcomes.md)).
- A responder with credits and an empty queue waits up to one `poll_interval` for an invocation that arrives
  between its grants. With the default of one second this is the latency floor of a cold call until the
  notification trigger is wired.
- A node that cannot decode a call's own data drops that invocation, so the call waits for the attempt lease
  rather than failing at once. It is the slowest path to `RESPONDER_LOST` and the only one that needs no new
  outcome.
- An op whose policy sets `progress_interval` can no longer be called or served, where before it was
  admitted and registered with the requirement silently inert. An operator who set one learns so at the
  first call and the first registration; the push pipeline still accepts it, as it accepts the other eight,
  because what a node serves is a property of the release rather than of the contract.
- The streaming frames of a Session are refused `UNIMPLEMENTED` by the name of what they need, and no op that
  could produce them can be registered, so the two rules are independent.

## Alternatives considered

**Answering `Welcome.sdk_status` from `Hello.sdk` and ignoring the metadata.** Rejected: the window is applied
to the metadata on every RPC, so the operator and the gate would read different values, and the `Hello`'s
fields are not even present on the RPCs a caller makes.

**Ignoring the `Hello`'s SDK fields where they disagree.** Rejected: it leaves the split identity in place and
makes the Control plane's record of SDK versions per client a value a responder chooses freely.

**Refusing a `Heartbeat` that carries progress in the listener.** Rejected: the listener holds no rules, and
the core is where the semantics it serves are decided. The op that could ask for progress is refused there
instead, so no Session of a served op ever carries a progress report in the first place; one that arrives
anyway renews the attempt's lease like any other heartbeat and is logged.

**Closing the Session for a `GrantInvocations` or a `Deregister` that names a registration it does not hold.**
Rejected: a registration whose lease the Backend lost leaves the Session under a responder that is still
granting for it, so the strict reading would end Sessions for a race the protocol itself creates.

**Completing an attempt whose invocation this node cannot decode, as a failure.** Rejected: it would need a
detail code no specification names, and the attempt lease already has the answer.

**Claiming on the heartbeat instead of the poll interval.** Rejected: it ties the latency of a cold call to
`responders.heartbeat_interval`, ten times the poll interval by default, and makes a responder's own cadence
decide how promptly the cluster dispatches.
