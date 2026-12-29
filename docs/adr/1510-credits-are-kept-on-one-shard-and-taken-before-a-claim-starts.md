# 1510. Credits are kept on one shard and taken before a claim starts

- Status: Accepted
- Date: 2026-12-28

## Context

A registration advertises credits; claims on every shard spend them. Counting them per shard would let a registration run more attempts than it advertised.

## Decision

The credits of a registration are kept on its keeper shard. A claim takes, on the keeper, the credits it may use (its `max`) before it starts anything, claims on the shards, and settles by refunding what it did not use. A keeper that is down refuses the claim up front as `NotExecuted`, so nothing is started and nothing over-reported. A settle that fails after attempts started never fails the claim: the whole reservation stays counted, so the ledger is too strict and never short: the registration may be offered fewer credits than it has until its next renewal advertises them afresh. A resend that only attaches to a credit it holds (`CreditTaken::Held`) refunds nothing.

## Consequences

A down keeper stops the claims of its registrations rather than letting them overshoot; the fixtures register responders whose credits are on a shard that stays up.
