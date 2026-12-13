# 0199. A claim chain is at most four claims a turn, and the continuation is the registration's next claim

- Status: Accepted. Amended by [0233](0233-a-use-case-that-awaits-the-backend-is-three-steps-and-only-the-first-and-last-touch-the-sessions-state.md)
- Date: 2026-12-09

## Context

A claim passes over at most a fixed number of entries of each queue and says when it stopped there, with a
continuation; the node claims again at once while the registration has credits ([0195](0195-the-node-claims-again-at-once-while-the-answer-says-it-stopped-at-the-bound.md)).
The loop that did so ran until the chain ended, so a queue with a great deal of junk ahead of one takeable
invocation held the Session in one call: no frame, heartbeat, Drain or token check was handled meanwhile.

## Decision

- A turn of a registration makes at most `CLAIM_CHAIN_BOUND` claims in a row, a named constant of 4 `[SD]`.
- At the bound the turn returns what it took and **keeps the continuation as the registration's next claim**,
  as an unanswered claim keeps its own. The Session then handles what is waiting (a frame, a Drain, a token
  expiry), and the following turn goes on from the continuation without waiting for a wake or the poll: a
  Session whose registrations have a continuation, credits and no claim to repeat is woken at once.
- A wake or a claim tick arriving between the two turns does **not** restart at the head: wakes that did would
  starve an invocation beyond the junk whenever they arrive faster than a chain completes. A claim that reaches the
  end of every queue leaves no continuation, and the next claim starts at the head.
- A claim that fails drops the continuation, so one the Backend refuses, or an unreachable Backend, is tried
  once and cannot make the Session claim in a loop. A claim whose answer is unknown is repeated with its own
  continuation, as before, at the claim tick.
- A Drain sets every credit to nothing, so the next turn makes no claim, and a claim whose answer is unknown is
  still repeated.

## Consequences

A Session is never held for longer than four claims. An invocation behind more than four bounds of junk is
reached after the Session handled its waiting frames, not after the poll. An entry that becomes takeable ahead
of the continuation is reached when a chain next ends and starts at the head.
