# 1520. The Redis adapter implements the shardable surface in one script per step, and a Redis of several endpoints is one sharded Backend

- Status: Accepted
- Date: 2026-12-28

## Context

The router of a sharded Backend ([ADR 1505](1505-a-sharded-backend-routes-each-operation-by-the-slot-of-its-call-or-fans-out-or-asks-the-home-shard.md)) needs, of each shard, the `ShardableBackend` steps: reserve, confirm and release a quota place, fence an admission, take, give, spend and settle the credits of a registration, lock and unlock a group limit, and the claim and expiry steps that take a place. Between two of these steps, on one shard, another may run.

## Decision

Every step is one Lua script on one shard, so its check and its write are atomic by the script; nothing is held across round trips. The keys are `resv:slots:{key_hash}`, `resv:rates:{key_hash}`, `resv:index`, `fence:{call_id}`, `credited:{reg_id}`, `glock:{op}:{group}` and `anchor:{claim}` (the anchor of a claim id, a hash of `state`, `shard`, `until`, `owner` and `lease`, with a native expiry; opening and settling compare the owner and the lease inside their scripts), all under `key_prefix`, in the `keys` table every script shares.

Covered by script atomicity, not by a test that holds a race open: reserve, confirm, release and free place; credit take, give, spend and settle; `lock_group` and `unlock_group` as compare-and-set on the token; `fence_admission` against the fence check `admit` makes in its own script. A reservation and a lock carry a lease that the shard adds to its own clock (30 s for a reservation, and the group lock per [ADR 1521](1521-a-claim-that-finds-a-group-lock-taken-asks-again-on-the-clock-port-and-a-backend-of-one-shard-does-not.md)); a fence is kept for an hour. No time stamped on one shard is compared on another. `admit.lua` takes a `mode` (`peek` or `placed`), and `claim.lua` and `claim_expired.lua` a replay flag, so that one script serves both the plain and the sharded path and a claim id sent again returns the stored answer. `register.lua` resets `credited:{reg_id}` when a registration begins anew. The layout version of a Redis of one shard does not change.

Under the test clock the runner appends the time after the caller's arguments, so a script that reads an optional trailing argument, or counts its arguments, would read the time as one. Every script therefore reads such an argument only within `ARG_COUNT`, the count of arguments the caller sent, which the time prelude defines (`#ARGV`, or `#ARGV - 1` under an injected clock); `#ARGV` and a default written as `ARGV[n] or …` are not used in a script, and a unit test over every script and the shared library fails on either.

## Consequences

An adapter that implements the trait can be a shard. A script grows with each mode it serves; the single-shard conformance suite still runs every script in its plain mode. Postgres does not implement the surface, so a Postgres Backend is one shard only.
