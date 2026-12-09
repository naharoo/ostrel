# 0087. One Session for every contract a responder serves

- Status: Accepted. Amended by [0211](0211-a-registration-declares-its-own-labels-where-the-node-lists-registration_labels.md), [0139](0139-the-node-serves-one-op-in-two-registrations-of-one-session.md), [0156](0156-a-responder-serves-an-invocation-by-the-registration-it-names-and-fails-the-attempt-of-one-it-cannot-place.md)
- Date: 2026-12-05

## Context

[ADR 0084](0084-rust-sdk-responder-runtime-and-handler-trait.md) decided that a responder is one Session with one
registration, so that a program serving two contracts or two groups runs two. That is the wrong default for the
program that matters most: a service usually answers for several protobuf packages, and each `serve` call opened its
own stream, heartbeat loop and token renewal. [§30.1](../spec/30-sdks-codegen.md) says one Session per process when
serving, and [§18.1](../spec/18-responders.md) says a process registers several times for several contracts or groups.
The maintainer decided that one responder program answers for the services of different packages over **one**
Session.

The wire already allows it: `Register`, `Registered`, `RegisterFailed`, `GrantInvocations`, `Deregister` and `RegState`
are keyed by registration, `Hello.resume.registrations` is a list, and the node caps the registrations of a Session
(`responders.max_registrations_per_session`). A test of the real Session conversation of the gRPC edge, with the core's
own credit accounting, serves two registrations of two contracts on one Session unchanged, so nothing on the node's side
had to change.

A **contract** is one protobuf package. The several services of one package are already one registration
(`Handlers::and`); what a program lacked was a way to declare several registrations. The unit of registration stays the
contract, and a `Handlers` value still belongs to one.

## Decision

**A responder is one Session with one registration per contract it declares.** This supersedes the first paragraph of
[ADR 0084](0084-rust-sdk-responder-runtime-and-handler-trait.md); everything else in it stands, now per registration
where it spoke of the registration. One `Hello`, one heartbeat loop, one re-authentication, one `Drain`, one `GoAway`.

**The builder is additive: `Serve::and_serve(handlers)`.** `client.serve(a).group(..).capacity(..).run()` is unchanged
and is the case of one registration. `and_serve` declares another registration of the handlers of another contract, and
`group`, `only`, `capacity`, `drain_timeout` and `label` that follow narrow the registration declared last, so each
registration has its own group, ops, capacity and drain timeout. Rejected alternatives are below.

**Instance labels are the Session's, not a registration's.** The `Hello` carries one label map and `Register` carries
none, so a label cannot belong to a registration on this wire. The labels of every registration are merged into the
`Hello`'s, and a label declared by two registrations is refused, whatever its value, because the Session would say it
once and one of the two would be silently lost. The bounds (16 labels, 256 bytes) apply to the merged set.

**The `Register` frames are written in declaration order, all of them right after the `Welcome`, before any answer is
awaited.** The first registration keeps the `reg_ref` a lone registration always had, `registration`, so what a responder
of one registration writes does not change; the later ones are `registration-1`, `registration-2` and so on.

**Credits and capacity are per registration, and nothing is granted until the node holds every registration.** Each
registration grants `capacity − its attempts in flight − the credits the node still holds for it`, so the invariant of
[ADR 0084](0084-rust-sdk-responder-runtime-and-handler-trait.md) holds for each, whatever the order in which the
registrations are served. An attempt counts against the registration it was taken for until the node says it is over.
Waiting for every registration means that a refusal of one is known before an invocation of another can be served, which
is what the next paragraph needs. Results are written under the same condition.

**An invocation is routed by its op, because it names nothing else.** `Invocation` carries no registration. The runtime
charges the credit to the registration that serves the op and remembers that registration for the attempt, so a result
is never charged to another registration's credits. This only works if an op belongs to one registration of the Session,
so **a program that serves one op in two registrations is refused before the node is reached**
(`OpServedTwice`). An invocation of an op no registration serves, or one the runtime cannot read when there are several
registrations and so cannot tell whose credit it used, ends the responder as a violation
(`SessionViolation::Unroutable`), as an invocation nobody granted a credit for does. A responder of one registration
answers both with a failure, as before.

**A node that refuses any registration ends `run` and names it; nothing is served with fewer ops than the program
asked for.** The error says the contract, the group, the reason and the violations (`OneRegistrationRefused`), and the
registrations the node had accepted are deregistered first, which no invocation can precede, since no credit was
granted. A responder of one registration reports the refusal as before (`RegistrationRefused`). The cap on registrations
per Session is the node's: the SDK cannot know it, and the node's refusal for exceeding it is a `RegisterFailed` like any
other, so it arrives here and is not swallowed.

**A second registration of one contract in one group is refused at build time** (`RegistrationRepeated`), never
discovered at the node. A program that wants the same contract in two groups declares the groups with disjoint ops,
which the previous paragraph's rule on ops allows.

**A resume restores every registration together.** `Hello.resume.registrations` lists each registration the responder
holds an id for, each named by its `reg_id`, with the in-flight attempts of all of them. A registration the node never
answered has no id and is registered afresh after the `Welcome`. Credits start over for all of them, since credits are
kept per node. A node that does not list `resume` gets every registration afresh.

**A drain waits for each registration's attempts up to that registration's own drain timeout.** `Drain {}` carries no
registration, so it stops the claims of the whole Session; each registration's attempts then run until its own timeout,
and an attempt still running at it is cancelled and reported `RESPONDER_FAILED/DRAIN_TIMEOUT`, as before. The Session
ends, with every registration deregistered, once no attempt is left that a registration still within its timeout owns:
a registration that waits less does not wait for one that waits longer, and one with no attempt does not make the Session
wait at all. The wait a responder makes without a Session, to deliver what it holds, is bounded by the longest timeout.
Waiting for the longest timeout everywhere was rejected: it would hold a short-timeout registration's handlers past the
time its program set.

## Consequences

- A program serves any number of contracts over one stream, one heartbeat loop and one token renewal; the single
  registration case writes the frames it wrote before, which a golden of the frame sequence pins.
- A node that cannot be shown to hold a registration serves none of them: a Session of several registrations is only as
  available as its slowest answer.
- An op cannot be served by two registrations of one Session, and an unreadable invocation cannot be answered with a
  failure when there are several registrations. Both follow from `Invocation` naming no registration; adding the
  registration to the frame would lift them and is a wire change for the maintainer.
- A mistake of the build, such as a missing group, is reported without saying which registration it was declared on.
- `Attempts::stop_all_for_drain` becomes `stop_for_drain`, which takes the predicate that selects the attempts.

## Alternatives considered

**A list of `Serve` values joined at the end** (`Serve::together([a, b])`). Rejected: every setting would be written
twice, once on each value and once on the join, and the common case of one registration would pay for the rare one.

**A `Handlers` value that holds several contracts.** Rejected: a registration belongs to one contract, and the descriptor
set and hash of `Register` are that contract's; a `Handlers` of two contracts would have to be split again to register.

**Per-registration labels.** Rejected: the wire has nowhere to put them.

**Granting each registration as soon as the node holds it.** Rejected: an invocation of one registration could then run
before the refusal of another is known, and `run` would fail with attempts already served by a responder that was never
whole.

**Waiting for the longest drain timeout.** Rejected above.
