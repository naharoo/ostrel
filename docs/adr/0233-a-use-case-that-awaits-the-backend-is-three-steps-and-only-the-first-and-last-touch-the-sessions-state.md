# 0233. A use case that awaits the Backend is three steps, and only the first and last touch the Session's state

- Status: Accepted
- Date: 2026-12-11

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

The existing methods (`claim`, `complete`, `renew`, `heartbeat_attempts`) are the three in a row on a `&mut` registrations,
so their behaviour and tests do not change; the Session's conversation runs begin and finish on its own state and
the ask in a task. A claim is one Backend claim per step: the chain of up to `CLAIM_CHAIN_BOUND` claims a turn is the loop going
on from the continuation, which the conversation already does between turns.

What finish rechecks, because the state may have changed since begin: the registration may have been given up (a claim booked
for a registration that is gone is delivered and left to its attempts' leases, as a claim of a given-up registration is
today); credits may have been granted (the claim spent only what it took); an attempt may have been ended by a heartbeat
(`ended` is idempotent). Each is pinned by a test in `credits_test.rs` or `mod_test.rs` named for the interleaving.

## Consequences

- No lock, no clone of the state, and nothing in `ostrel-core` knows about tasks.
- The edge's seam for these four use cases is three functions each, and the composition root binds all three to the same
  `ResponderSessions`.
- A use case that awaits the Backend is written in three steps from now on, as the stream steps of M3e will be.

## Alternatives considered

- Keeping one function per use case and passing `Arc<Mutex<_>>`: see [0232](0232-the-session-conversation-runs-its-backend-steps-concurrently-and-the-loop-alone-books-them.md).
