# 0076. Core attachments, the call deadline, cancel and the bound on a stop

- Status: Proposed
- Date: 2026-12-04

## Context

After a responder claimed a call's attempt, Ostrel itself can still end the call in two ways
([§11.10](../spec/11-call-lifecycle.md)): the call's own deadline ([§11.9](../spec/11-call-lifecycle.md)) and an
explicit cancel ([§17](../spec/17-cancellation-detach-attach.md)). Every other stop reason — an attempt timeout,
a progress timeout, a collect policy satisfied — needs retries, progress requirements or Broadcast, which the
core loop does not serve. Meanwhile every party waiting on the call is an **attachment** with a deadline of its
own, and §11.11 bounds a handler that ignores its cancel with an optional `housekeeping.stop_grace`
([ADR 0037](0037-stop-grace-default-unset.md)).

The Backend owns the state and the atomicity of each of these transitions
([§19.1](../spec/19-backend-abstraction.md)): `resolve(Deadline)` ends or stops a call from whichever state it
is in, `cancel` does the same for a cancel, `resolve(StopGraceExpired)` gives up on a stopping attempt, and each
of them fills in the `executed` of the outcome it decides ([§12.5](../spec/12-outcomes.md)). What is left to the
core is which transition to make, when a node makes one rather than waiting for a reaper, and what the parties
waiting are told.

Several points of §11.9, §11.10 and §17.4 are `[SD]`, silent, or not answerable from the state the port
exposes:

- [§11.9](../spec/11-call-lifecycle.md) gives a party whose own deadline passes `DEADLINE_EXCEEDED` "with the
  call's current `executed`", but [§12.5](../spec/12-outcomes.md) defines `executed` only for a call's **final**
  outcome, and the port has no read for a non-terminal one.
- [§11.9](../spec/11-call-lifecycle.md) has "any node whose attachment timer fires at the call deadline itself"
  invoke the transition, which does not say what a party whose own deadline is earlier or later does when it
  notices the call deadline, nor what happens when the Backend took the transition but still shows no outcome.
- [§17.3](../spec/17-cancellation-detach-attach.md) answers all attachments `CANCELLED` "immediately", without
  saying what carries the answer to a party waiting on another node.
- [§17.4](../spec/17-cancellation-detach-attach.md) gives an attach "its own deadline (`timeout` from the attach
  header, tightened to the op's policy timeout)" and says nothing about a timeout of zero or one that no
  instant can hold.
- [§12.2](../spec/12-outcomes.md)'s `RESULT_EXPIRED` "contains original final code in `detail_code`" and the
  `executed` "of original", without saying where a node reads them once the result is gone.
- [§17.4](../spec/17-cancellation-detach-attach.md) answers a lookup `REJECTED/NOT_FOUND` when the record is
  gone, which does not say what a party already waiting is told when the record vanishes under it.
- Attachments have "no backend record `[SD]`", which is already decided and is cited here rather than
  re-decided.
- [§17.2](../spec/17-cancellation-detach-attach.md)'s `authz.cancel` and
  [§17.4](../spec/17-cancellation-detach-attach.md)'s fixed attach rule say who may cancel and who may attach,
  but neither says what a party that may not is told, and nothing in the plan applied either rule: M1-24
  compiled both and left them uncalled.

## Decision

**Every attach, status read and cancel applies the rule that governs it.** `CallAuthz` calls
`ostrel-auth`'s `authorize_attach` for attaching and for a status read, and its `CancelRule` — the op's own
`authz.cancel` where its contract sets one, else the cluster's — for a cancel; neither rule is reimplemented or
copied. Both need the dedup scope of the party asking, which the call's op computes, so `CallAuthz` reads the
call's op from the record and the policy this node holds for that op, and `resolve_scope` loses the request
parameter it never read so that a party which names a call rather than making one has a scope too. The
principal the record and the audit log keep is the client the node authenticated, never a value a caller
supplied.

**A party the rules refuse is told exactly what a party that named a call that does not exist is told.** Both
get `NotFound`, whose outcome is `REJECTED/NOT_FOUND` with `executed: NO` and no call id. A
`PERMISSION_DENIED` would confirm that the call id is real, which is the oracle the control port's 401 was
hardened to remove, and a call id appears in logs, in the UI and in `registrations()`, so a party may hold one
it has no claim to. [§11.1](../spec/11-call-lifecycle.md) step 3 already answers `REJECTED/NOT_FOUND` for an op
that exists but is not exposed, "to avoid leaking op existence"; this is the same rule for calls.
[§12.1](../spec/12-outcomes.md) keeps the call id out of a `REJECTED` outcome, so the two answers are identical
to the byte. Which refusal it really was is logged once, by `log_refusal`, so an operator can tell them apart
where no party can — as [§12.6](../spec/12-outcomes.md) already requires of a denied CEL clause.

**Every way of failing to apply a rule denies.** A denial, a record whose op is not an op id, an op whose
policy this node lost or whose options its configuration makes INVALID, and a party whose scope cannot be
computed all collapse to the same answer: a node that cannot evaluate a rule must not act as though the rule
had allowed. The refusals that arise *after* a party is authorized keep their own diagnostics, because by then
the party is entitled to them.

**An attachment is the proof that the rules allowed the party that holds it.** The rules are applied when it is
made, and the reads that follow do not apply them again: re-reading the op's policy every `poll_interval` would
let a configuration change silently cut a caller off from the call it is already waiting for, and the node
holds nothing else by which that party could reach another call.

**A party that ran out of its own time while the call ran on reports `executed: UNKNOWN`.** The call is not
affected and its handler may still be executing, so `NO` would be a promise the node cannot keep and `YES` one
it cannot know; `UNKNOWN` is the only answer that never weakens a delivery guarantee. The node never derives
§12.5's call-level `executed` itself: where the record already holds an outcome the Backend decided — the final
one, or the pending one of a stopping call — the party gets that outcome verbatim, `executed` included.
`gave_up` is the one home for the outcome of a party that leaves early.

**A read that finds Backend time past the call's deadline makes the deadline transition, whatever the party's
own deadline is.** It is what makes the end of a call prompt for everyone, and it is sound from any node
because `resolve(Deadline)` is idempotent and checked against the Backend's own clock. An outcome the Backend
has already decided beats it: the first outcome decided for a call is the one every party gets
([§11.10](../spec/11-call-lifecycle.md) step 4b), so a party reads the pending outcome before it tries to decide
anything. A `Stale` answer, and a transition that applied while the record still shows no outcome, both leave
the party reading the call again every `housekeeping.poll_interval`.

**A waiting party reads its call no later than its own deadline, and never sooner than a poll interval after a
stale deadline.** `step` returns the smaller of the poll interval and the time the party has left, which keeps
a short attachment from overshooting its own deadline by up to a poll interval, and the poll interval alone once
a deadline is stale, which keeps a node from spinning on a Backend whose clock has not caught up.

**"Immediately" for a cancelled or deadline-stopped call means "without waiting for the handler".** The
pending outcome the Backend records answers every party on its next read of the call, or as soon as the call's
own notification channel wakes the node that holds it (M1-29). Nothing in the core waits for the stopping
attempt to end, which is what §17.3 and §11.10 step 7 require; a node does not reach into another node's
waiters.

**`RESULT_EXPIRED` keeps the code, the execution and the attempts of the outcome the call ended with, and
nothing else.** Those are what §12.2 says survive, they come from the outcome on the record rather than from
anything the node derives, and keeping only them makes the refusal small enough to return by value.

**A record that vanishes under a waiting party answers it exactly as a fresh attach would:
`REJECTED/NOT_FOUND`.** One rule reads a call for attaching, for a status read and for a party already waiting,
so none of the three can disagree about a call; [§22.6](../spec/22-clustering-reapers.md) already documents a
re-attach after a Redis failover getting `NOT_FOUND`.

**A re-attach may outlive the call it attaches to, deliberately.**
[§17.4](../spec/17-cancellation-detach-attach.md) gives an attach "its own deadline (`timeout` from the attach
header, tightened to the op's policy timeout)" and names no second bound, so an attachment made late with a
full timeout can reach past the call's own deadline. It is left unclamped: the call deadline fires first and the
party gets the outcome it decided, which is a better answer than being cut off a moment early, and clamping
would make a re-attach's deadline depend on a call's admission time, which the attaching party does not know.

**A node refuses rather than guesses when it cannot place an attachment in time.** A timeout of zero, a timeout
that is not a whole number of microseconds, a deadline beyond the largest instant Backend time holds, and
Backend time that has itself left that range each refuse the attach with a typed error. Every instant the core
computes goes through `instant_after`, which is checked.

**The stop grace is the Backend's to apply, from the value the admission copied onto the call record.** The
core holds no stop grace of its own and reads none from the current configuration: `give_up_stopping` asks the
Backend to end a stopping attempt, and the Backend decides from the call's own copy whether the grace has run
out — so a configuration change never moves the grace of a call already running, and a call admitted without
one holds its records until its handler ends ([ADR 0037](0037-stop-grace-default-unset.md)).

**The unreachable states and stop reasons are absent from the core rather than refused at runtime.** Nothing in
this work package matches on `WAITING` or `BACKOFF`: a lookup distinguishes only a terminal call from one in
progress, and the deadline transition names a call, not a state, so the two states the core loop never reaches
need no branch. The stop reasons that need retries, progress requirements or Broadcast are simply not
expressible: `cancel` takes a `CallId`, so cancel by idempotency key cannot be asked for, and `give_up_stopping`
and `reach_deadline` pass `Next::Final`, so no continuation can be. A Broadcast call is refused by name with
the port's `UnsupportedFeature::Broadcast` where it is the record that says so, because a record is read at
runtime.

**Dropping an `Attachment` is a Detach.** An attachment holds a call id and a deadline, no Backend handle and
no `Drop`, so a request-response party that stops waiting cannot touch the call it waited on
([§17.4](../spec/17-cancellation-detach-attach.md)). There is no `detach` function to call and nothing for one
to do.

## Consequences

- M1-30 is a translation layer. `Attach(AttachHeader)` becomes `Attachments::attach`; `GetCall` becomes
  `Attachments::look_up`, with `Attachments::finished` for `include_result`; `Gateway.Cancel` and the in-stream
  `CancelCall` frame become `cancellation::cancel`; the `Detach` frame drops the `Attachment`; `Invoke` builds
  the caller's attachment with `Attachment::of_caller` and does not re-read the call it just admitted. Every
  refusal already carries the `Outcome` the `Final` frame needs (`AttachRefused::outcome`).
- M1-29 calls `deadline_due` for a due `CallDeadline` entry and `give_up_stopping` for a due `StopGrace` entry,
  and wires the `Call(call_id)` subscription that wakes a waiting node before its next read.
- `Attachments::wait` sleeps on tokio's timer, so a node that holds many attachments holds one task each; the
  reads are what make it converge, and a notification only makes it prompt.
- Applying the rules costs one read of the node's loaded revisions and one CEL evaluation per attach, status
  read and cancel, and one more evaluation for the party's dedup scope. A cancel now reads the call before it
  writes; the read is a decision before the transition, as admission's is before `admit`
  ([§11.1](../spec/11-call-lifecycle.md)), and a call that completes between the two is harmless because
  `cancel` is idempotent and answers with the outcome it already has.
- The rules are read from the op's **current** policy, not from the snapshot the call was admitted with, so an
  operator who tightens `authz.cancel` reaches the calls already in flight. Where the op's scope expression has
  changed since admission, the scope arm of either rule stops matching, which denies rather than allows.
- A party the rules refuse cannot tell a call it may not have from one that does not exist, which also means
  it gets no diagnostic for a legitimate mistake. The node's log is where that distinction lives.
- Control-plane operators and admins, who [§17.2](../spec/17-cancellation-detach-attach.md) says may always
  cancel, have no path yet: the control plane's cancel arrives with M5, and no control identity reaches these
  use cases.
- In M1 a call keeps its record and its result for the same `result_retention`, so a Backend normally answers
  `NOT_FOUND` rather than `RESULT_EXPIRED`; the latter is the answer only where a Backend keeps the record
  longer, which is what a dedup window will do from M2.

## Alternatives considered

- **Deriving the call's current `executed` from the record's attempts.** Rejected: it re-implements
  [§12.5](../spec/12-outcomes.md) outside the Backend that owns it, and for a call that is still running it
  would answer `NO` for a party whose handler may yet run.
- **Letting a party give up on its own deadline before it looks at the call's.** Rejected: the caller of a
  unicast call has the call's own deadline, so it would never make the transition §11.9 asks it to make, and
  the end of every call would wait for a reaper.
- **Answering a vanished record with `INTERNAL`.** Rejected: a record that is gone is the `NOT_FOUND` of
  §17.4, and a second answer for the same fact would let a party waiting and a party attaching disagree.
- **A `detach` function that does nothing for request-response calls.** Rejected: it is dead code until
  streaming makes a detach cancel the call ([§16.7](../spec/16-streaming.md)).
- **Keeping the whole original outcome in `RESULT_EXPIRED`.** Rejected: it is 208 bytes of refusal for three
  values the spec names, and it invites a node to hand a caller a result it no longer has.
- **Answering a party the rules refuse with `REJECTED/PERMISSION_DENIED`.** Rejected: it tells that party the
  call id it named is real, which is exactly what it must not learn, and it buys only a diagnostic that the
  node's log already carries.
- **Leaving the two rules to the gRPC edge.** Rejected: the edge holds no business rules
  ([§3.4](../spec/03-architecture.md)), and the disclosure decision would then live in the edge, where every
  future listener would have to make it again.
- **Re-applying the rules on every read of a call a party already waits on.** Rejected: it would let a
  configuration change cut a caller off mid-call, and it buys nothing the attach did not already decide.
- **Reading the rules from the policy snapshot the call carries.** Rejected: the snapshot keeps the expressions
  as text but not the layer that supplied them, so a node could not tell a contract's rule from the cluster's,
  and an operator tightening `authz.cancel` would not reach the calls in flight.
