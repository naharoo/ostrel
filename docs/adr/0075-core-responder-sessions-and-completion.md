# 0075. Core responder sessions: registration, credits and the result a responder reports

- Status: Accepted
- Date: 2026-12-04

## Context

A node runs four things for a responder's Session ([§18.1](../spec/18-responders.md)–[§18.6](../spec/18-responders.md)): it
accepts the registrations the responder declares, it keeps the credits the responder grants and claims
invocations with them, it records the results the responder reports ([§9.12](../spec/09-registry.md),
[§12.4](../spec/12-outcomes.md)), and it keeps the Session authenticated. The gRPC frames that carry all of
this are the edge's; the rules are the core's.

Several points are `[SD]`, silent, or not reachable with the state the spec's own structures expose:

- [§18.4](../spec/18-responders.md) bounds instance labels at "≤ 16 labels, ≤ 256 B each `[SD]`" without
  saying what a label's bytes are, and says the settings are "validated at registration" although
  [§18.1](../spec/18-responders.md) step 2 carries the labels in `Hello`, before any `Register`.
- [§18.4](../spec/18-responders.md) caps `capacity` at `caps.max_capacity_per_session` and says nothing about a
  capacity of zero.
- [§18.1](../spec/18-responders.md) step 3 requires the ops of one registration to belong to one contract
  `[SD]` without naming the reject reason, and [§12.3](../spec/12-outcomes.md) gives
  `INCOMPATIBLE_CONTRACT` only to a registration whose contract disagrees with the latest revision.
- [§18.5](../spec/18-responders.md) has the SDK grant credits "up to `capacity − in_flight`" and the node keep
  "a local credit counter per registration", without saying which of the two bounds what the node claims.
- [§19.3](../spec/19-backend-abstraction.md)'s `claim_invocations` is "idempotent by `c.claim_id`" and nothing
  says where a claim id comes from.
- [§18.6](../spec/18-responders.md) answers `ResultAck{accepted: false, retry: true}` when "the node cannot
  reach the backend", which is the one place a node asks an SDK to retry; it does not say what a node answers
  when it can reach the Backend but cannot check the result against the contract the call snapshotted.
- [§12.6](../spec/12-outcomes.md) truncates a responder's `detail` to 1 KiB `[SD]` and removes its control
  characters; `detail_code` and `AppError.message` reach a caller the same way and are not mentioned.
- [§18.1](../spec/18-responders.md) step 7 closes a Session whose token is not renewed by expiry, without
  saying whether a renewal may change the Client or arrive after the expiry.
- `responders.max_registrations_per_session` ([§7.4](../spec/07-configuration.md)) has no sentence that
  enforces it.
- [§18.3](../spec/18-responders.md)'s `reg_id` is `[SD: r_ + UUIDv7]`, which M1-03 already settled as `RegId`.

## Decision

**An instance label is its name and its value together, bounded at 256 bytes, and at most 16 of them; a label
without a name is refused.** The bound exists to bound what every attempt of the responder stores, which is
the pair, so the pair is what is measured. `InstanceLabels` is a newtype with a validating constructor and
`MAX_INSTANCE_LABELS`/`MAX_INSTANCE_LABEL_BYTES` are its only home.

**The labels are parsed where they arrive, in the Session's `Hello`.** `ResponderInstance::new` refuses a
Session whose labels break their bounds, instead of refusing each of its registrations in turn. This refuses
earlier and more loudly than [§18.4](../spec/18-responders.md)'s "validated at registration" and keeps the
labels parsed exactly once, so no registration carries unvalidated text.

**A capacity of no invocation is refused.** Such a registration can never claim anything, and accepting it
would make its group count as a live registration, which turns a call that would have ended `NO_RESPONDERS`
into one that ends `OVERLOADED` — a worse answer for the caller. Refusing loudly weakens nothing.

**A registration that names ops of two contracts is `REJECTED/INVALID_ARGUMENT`.** The frame carries one
descriptor set and one hash, so ops of two contracts make the frame contradict itself; that is a malformed
request, not two contracts disagreeing. `INCOMPATIBLE_CONTRACT` stays for
[§9.8](../spec/09-registry.md)'s own answers and for an op the latest revision does not have.

**Every registration rule is checked in one order, and the Backend is written to only after all of them
passed**: the request's own shape and settings, then the room the Session has left, then the ops against the
revision the node holds (present, valid, and inside what the core loop serves), then `authz.serve` for every
op, and only then the responder's descriptor set — whose canonicalisation is the one expensive step, so an
unauthorized responder never pays for it. A failure of `authz.serve` refuses the whole registration with
`PERMISSION_DENIED` ([§18.3](../spec/18-responders.md)) and the responder is never told which rule failed
([§12.6](../spec/12-outcomes.md)).

**`responders.max_registrations_per_session` is enforced at registration**, which is a node's only chance to
enforce it; re-registering a `reg_id` the Session already holds takes no further room, so a resume of a Session
at the limit still works.

**A responder's descriptor set must hash to the hash it declares.** [§9.8](../spec/09-registry.md) caches
descriptor sets by that hash, so a set that hashes to anything else is refused rather than cached under a hash
it does not have.

**The SDK bounds its grant and the node bounds what it claims.** The node's ledger keeps one credit counter and
one in-flight list per registration and never lets `credits + in_flight` exceed `capacity`; a grant that asks
for more is taken only as far as there is room and reports the rest as refused, so an over-granting responder
is visible rather than silently clamped. The attempts a resume re-binds were claimed on an earlier Session and
are not in the new Session's ledger: the SDK's own `capacity − in_flight` already accounts for them, so the
node's bound stays correct without reading every call's record.

**The credits a registration advertises have one home: the node's ledger.** `renew` reports them, the Backend
stores them, `members()` sums them, and M1-26's group selection reads that sum.

**A registration's claim id is its `reg_id` and the number of claims the Backend has answered.** It is unique
within the Session and across Sessions, and it advances only when the Backend answered, so a claim the node
repeats after a failure carries the same id and the Backend replays it instead of claiming more invocations —
which is what [§19.3](../spec/19-backend-abstraction.md)'s idempotency is for.

**A result the node cannot check against the call's contract is answered
`ResultAck{accepted: false, retry: true}`**, like a Backend the node cannot reach. Another node may hold the
revision, and [§18.6](../spec/18-responders.md) has the SDK deliver the result again "until the attempt state
is `GONE` or acknowledged", so the attempt's lease remains what ends it. The alternative — ending the attempt
`RESPONDER_FAILED/INVALID_RESPONSE` — would blame the responder for the node's own gap.

**A result that carries no payload is never checked against a contract.** A failure and a cancel
acknowledgement carry none, so a stopping attempt can always end, even on a node that no longer holds the
call's contract. The split is a type (`CheckableResult`), so no code path can ask for a contract it does not
need or forget one it does.

**Every string a responder supplies is sanitised the same way**: `detail`, `detail_code` and
`AppError.message` all pass through [§12.6](../spec/12-outcomes.md)'s rule — control characters removed, then
cut to 1 KiB at a character boundary. All three reach a caller, so all three carry the same risk, and a
responder's stack trace never survives because the line breaks that hold it together are control characters.

**A `ReAuth` must arrive before the Session's token expires and must belong to the Client the Session
authenticated as.** A Session serves the registrations that one Client was authorized to serve, so its identity
never changes; and once the token has expired the Session is closed, so no later frame revives it. Closing a
Session ends nothing it claimed: its registrations and its attempts keep their leases, so the handlers run on,
their results reach another Session, and the `AttemptLease` reaper ends them if they do not.

**The lease end a `Registered` reports is the node's own reading of Backend time plus `lease_ttl`**, as a
call's deadline is at admission; the Backend's own value arrives with the first renewal, which is the one that
counts. An end beyond the largest instant Backend time holds refuses the registration rather than saturating.

**`UnsupportedFeature` refuses by name in two places.** A registration for an op whose call semantics the core
loop does not serve yet is refused with the core's own `UnsupportedFeature`, which already has one home in
`supported_semantics` (moved out of `admission`, since it is a rule about the whole core loop, not about
admission). A result whose call allows a second attempt is refused with the port's `UnsupportedFeature::Retries`,
because the continuation the retry algorithm would decide is the port's concern.

## Consequences

- M1-31 is a translation layer: it parses frames into `RegistrationRequest`, `ResumeRequest` and
  `ReportedResult`, keeps one `SessionRegistrations` and one `SessionToken` per Session, and turns
  `RegisterRefused::reason()`/`violations()` into `RegisterFailed` and `ResultRefused::ack()` into `ResultAck`.
- Every value a responder sends is parsed once, at the core's boundary, so no refusal lives in the edge.
- A registration costs one canonicalisation and one read of the latest revision's ops. [§9.8](../spec/09-registry.md)'s
  cache of descriptor sets by hash is not built yet, so a responder that reconnects pays for it again.
- The node's credit bound is a second line of defence, not the first: an SDK that never grants more than
  `capacity − in_flight` never meets it.
- A responder that reports a result for a call whose contract the node has lost keeps retrying until the
  attempt's lease ends, which costs it one lease rather than a wrong outcome.
- `#[expect(clippy::result_large_err)]` is avoided by boxing the denial inside `RegisterRefused::ServeDenied`,
  which keeps a refusal small enough to return by value.
- **A resume re-binds whichever registrations the responder names, and nothing checks that it owns them.**
  [§18.2](../spec/18-responders.md) has the SDK name its `reg_id`s, and a `Registration` records the session,
  the node, the group, the ops, the capacity and the labels — but not the Client it belongs to, so neither the
  Backend port nor the core can tell a reconnecting owner from a responder naming another instance's id. Two
  things bound it: a resume re-runs `authz.serve` for every op, so the other responder is already authorized
  for that group and those ops, which makes this disruption inside one authorization scope rather than a
  cross-tenant leak; and a `reg_id` is a UUIDv7, unguessable though not secret, as it appears in logs, in the
  UI and in `registrations()`. Closing it means recording the owning Client on the registration and refusing a
  resume from a different one, which changes the port, both Backends and the conformance suite. The maintainer
  decided it belongs to the milestone that hardens reliability semantics rather than to the core loop.

## Alternatives considered

- **Validating instance labels per registration.** Rejected: the labels arrive once, in `Hello`, and parsing
  them again for every registration is the re-validation that parse-don't-validate exists to avoid.
- **Accepting a capacity of zero.** Rejected: it makes a group look alive to group selection while it can
  never claim, which turns `NO_RESPONDERS` into `OVERLOADED`.
- **Refusing a Session that grants more credits than its capacity leaves.** Rejected: credits are flow
  control, and [§18.5](../spec/18-responders.md) puts the bound on the SDK; reporting the refused part keeps
  the over-grant visible without ending a Session the spec does not end.
- **A claim id from a UUID.** Rejected: a repeated claim would carry a new id, so the Backend would claim more
  invocations instead of replaying the ones the node lost.
- **Ending the attempt `INVALID_RESPONSE` when the node cannot read the call's contract.** Rejected: it blames
  the responder for Ostrel's gap and ends a call that another node could have completed.
- **Reading each call's record on a resume to book its attempt against its registration.** Rejected: the SDK's
  own grant already accounts for the attempts it holds, so the reads buy nothing.
- **Letting a `ReAuth` change the Session's Client.** Rejected: the Session's registrations were authorized for
  one Client, and re-authorizing them on every frame is not what [§18.1](../spec/18-responders.md) describes.
