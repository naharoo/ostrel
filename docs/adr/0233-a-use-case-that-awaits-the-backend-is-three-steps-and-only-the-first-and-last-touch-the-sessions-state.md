# 0233. A use case that awaits the Backend is three steps, and only the first and last touch the Session's state

- Status: Accepted. Amends [0199](0199-a-claim-chain-is-at-most-four-claims-a-turn-and-the-continuation-is-the-registrations-next-claim.md)
- Date: 2026-12-11

Amends [0199](0199-a-claim-chain-is-at-most-four-claims-a-turn-and-the-continuation-is-the-registrations-next-claim.md).

## Context

The use cases of `ostrel-core`'s `responders` (`claim`, `complete`, `renew`, `heartbeat_attempts`) read the Session's
registrations, await the Backend, and write the registrations from the answer, with the registrations held by `&mut`
across the await. The Session's conversation hands the whole `Session` to each use case and takes it back, so only one
can run at a time. [0232](0232-the-session-conversation-runs-its-backend-steps-concurrently-and-the-loop-alone-books-them.md) runs them concurrently, and
the rules about the registrations (`credits`, `capacity`, the claim numbering and the replay window) must hold unchanged.

## Decision

Each of the four use cases is the composition of three steps, each its own function of `ResponderSessions`:

1. **begin**: reads the registrations and the instance and decides what the Backend is to be asked, in one synchronous turn,
   making the changes that must precede the call (giving up claims whose replay window passed, marking a claim begun,
   taking the unanswered reports of the last heartbeat). It returns a value that owns everything the call needs, or
   nothing to ask.
2. **ask**: awaits the Backend with that value and nothing of the Session; it returns the Backend's answer with what
   the third step needs.
3. **finish**: books the answer in the registrations in one synchronous turn, and returns what the use case answers.

The Session's conversation runs begin and finish on its own state and the ask in a task. A heartbeat's renewal and its
pass of attempts are two Backend questions in one step; resume still runs the pass inline (`heartbeat_attempts`). The
methods that ran a whole use case on a `&mut` registrations (`claim`, `renew`, `complete`) are gone from the product: tests
drive the same steps in a row through helpers that exist only in tests, so no test runs a path the node does not.

**One claim is one step.** The chain of up to `CLAIM_CHAIN_BOUND` claims a turn of
[0199](0199-a-claim-chain-is-at-most-four-claims-a-turn-and-the-continuation-is-the-registrations-next-claim.md) existed so that the
Session handled its frames between two turns; with a claim as a step of its own the Session handles its frames
between any two claims, so the bound has no purpose and is removed, and the registration's next claim goes on from
the continuation as soon as the claim before it is booked, with no wake or poll. What follows from it, and is
measured in the next part: the hand-off of a wake ([0220](0220-a-notification-wakes-one-registration-per-op-and-group-and-a-claim-that-took-something-wakes-the-next.md)) is decided after
every claim, not once per turn. A claim that took nothing and stopped at the bound ends `Unfinished`, which wakes the
next registration of its group as a claim that took something does, so the `passed_over` of a claim earlier in a
chain is not carried to the last one and nothing is lost by it. What a claim took is delivered when the claim is
booked, whatever a later claim does.

**What a claim in flight owes.** A registration with a claim in flight is marked, and the core refuses a second begun
claim of it (`ClaimInFlight`): two claims would carry one claim id, which the Backend replays instead of claiming more,
and a rule of the registration is kept by the core and not by the adapter that schedules the claims. A registration given
up while its claim is in flight stays, released, until that claim is booked: what it took is booked as re-homed attempts
and delivered (the spec allows an `Invocation` that names a registration the responder gave up), and a claim whose answer
was lost is still owed its repeat. A claim that failed for such a registration and owes nothing lets the entry go.

What finish rechecks, because the state may have changed since begin: the registration may have been given up (above);
credits may have been granted (the claim spent only what it took); an attempt may have been ended by a heartbeat
(`ended` is idempotent). Each is pinned by a test in `credits_test.rs` or `mod_test.rs` named for the interleaving.

## Consequences

- No lock, no clone of the state, and nothing in `ostrel-core` knows about tasks.
- The edge's seam for these four use cases is three functions each, and the composition root binds all three to the same
  `ResponderSessions`.
- A use case that awaits the Backend is written in three steps from now on, as the stream steps of M3e will be.

## Alternatives considered

- Keeping one function per use case and passing `Arc<Mutex<_>>`: see [0232](0232-the-session-conversation-runs-its-backend-steps-concurrently-and-the-loop-alone-books-them.md).
