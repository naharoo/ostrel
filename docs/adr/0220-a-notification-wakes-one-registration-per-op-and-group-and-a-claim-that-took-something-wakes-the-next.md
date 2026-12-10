# 0220. A notification wakes one registration per op and group, and a claim that took something wakes the next

- Status: Accepted
- Date: 2026-12-10

Amends [0186](0186-a-registration-is-woken-by-the-notifications-of-its-queues-and-polls-where-it-has-none.md).

## Context

[ADR 0186](0186-a-registration-is-woken-by-the-notifications-of-its-queues-and-polls-where-it-has-none.md) woke every
registration of a group with credits on each notification for its queues. They raced for the call and the claim
script settled it, so a thousand idle registrations made a thousand claim scripts per enqueue: about 28 s of
queueing on Redis's one thread in all ([`benchmarks/m2.md`](../benchmarks/m2.md)). The maintainer decided (M2-5
decision 3) that a node wakes one registration per op and group that has credits on a notification, and a claim
that took something wakes the next. The poll and the drain rule stay. Each registration read its own subscription, and
the credits a registration holds are state of its Session, so the pick needs a step that belongs to the node, not to a
registration.

## Decision

- **One wake per queue notified.** The node holds one subscription per queue channel its registrations watch
  (`QueueWakes`), shared by every Session, and reads each notification once. A notification for the queue of a group
  wakes one registration of that group that serves the op; one for the unassigned queue of an op wakes one registration
  of each group that serves it. A registration is a candidate when it has a credit and holds its wake (the feed it
  asked for beside its frames). A burst wakes one registration per notification, so a call is never claimed for by more
  registrations than there were notifications.
- **The order is the order of the `RegId`s**, in turn after the registration woken last for that op and group, and
  round again. An idle registration is chosen before one that is claiming.
- **A claim that took something wakes the next.** It reports what it came to. `Took` (it took an invocation) and
  `Unfinished` (it stopped at the bound of a turn, [ADR 0199](0199-a-claim-chain-is-at-most-four-claims-a-turn-and-the-continuation-is-the-registrations-next-claim.md),
  and goes on from its continuation at its next turn, as it did) wake, for each op the registration serves, the next
  registration of its group. A claim that took nothing and passed over nothing wakes no one: the queue is empty for
  the group. A claim that took nothing but passed over an invocation another registration of its group may take (the
  claim's answer says so, `Claimed::passed_over`: an invocation that avoids its Session) passes the wake it answered on,
  as a registration that cannot use it does. A claim is any claim, whether a wake, a poll or a grant started it.
- **A wake that cannot end in a claim is passed on.** A registration that has no credit left, whose responder drains,
  whose watch or Session is gone, whose claim made nothing (`NotMade`) or failed (`NotExecuted`, ambiguous or
  internal: the registration repeats an ambiguous claim at its next tick as before) gives its wake to the next
  registration. A wake goes round each registration that can be woken once, and then stops.
- **A notification during a claim is not lost.** It wakes another idle registration, or, when every candidate is busy,
  makes the claiming one claim again when its claim ends. A registration that is woken and not yet claiming holds at
  most one wake.
- **The subscription is the node's.** A registration's request for its wake (still beside its frames, bounded by
  250 ms, repeated at each claim tick until it holds it, never inside a claim) makes the node subscribe to the channels it
  does not hold yet, one Backend call for all of them, and gives the registration its feed. A subscription the Backend
  ends ends the feeds that came from it, and the registrations ask again at their next tick. A subscription no
  registration watches any more is let go.
- The drain rule and the poll are unchanged; a registration that is not a candidate claims at its poll.

### What is left to the poll, and why that is acceptable

- A notification the Backend dropped (a subscriber that fell behind `INBOX_CAPACITY`, a Redis connection restored
  after the notification): as in 0186.
- A registration whose wake is not open (the Backend refused or stalled the subscription, or ended it): it is not a
  candidate, as it claimed at its poll before. Other registrations of the group with a wake are woken meanwhile.
- A wake that every registration with credits passed on (the Backend failed each claim): each tried once, then the
  poll.
- A queue that still holds entries this group cannot claim (`group_max_in_flight`, entries only another group may
  claim, entries expiring): they are the same for every registration of the group, so a claim that took nothing wakes
  no one and they wait for the poll as before. An entry that avoids the Session of the registration the wake reached
  is not among them: the claim says it passed over it and the wake goes on to the next registration, each once. When
  no other registration of the group has credits, the entry waits for the next wake or the poll once its second is
  over.
- A wake owed to a registration whose Session is busy with a frame waits for that Session's turn, and the other
  registrations are not woken for it meanwhile; the poll of the others does not shorten it. Only the Session's own
  loop, bounded by the work of one frame, is waited for.
- Two nodes each wake one registration of a group, so an enqueue costs at most one claim script per node plus the one
  of the chain.

## Consequences

- An enqueue with a thousand idle registrations makes one claim script that takes the call and one that finds the
  queue empty, wherever the registrations are held (a test counts the claims at the fake Backend).
- A busy queue is drained by a chain of claims, each taking something, one registration after the other; the registration
  that took is not woken again before the others have had a turn.
- The node holds a lock for each pick and each credit change; both are short and never held across a wait.
- A node that publishes no notifications still holds no wake and polls.

## Alternatives considered

- A pick inside each registration's watch, from the notification it read: each registration reads its own copy, so
  nothing says which one is "the" one without shared state, and the credits are another Session's.
- Waking a registration by asking the Backend which have credits: the node already knows the credits of its own
  registrations, and it would add a round trip to every enqueue.
- Passing a failed wake to the next registration without a bound: a Backend that fails every claim would pass it round
  for ever.
