# 1515. The catalogue runs on shards whose clocks are apart, with the keyed calls listed as deferred

- Status: Accepted. Amended by [1577](1577-a-test-of-the-catalogue-sets-the-clock-of-the-shard-that-holds-its-call-and-the-node-keeps-the-clock-of-the-home-shard-until-m15.md)
- Date: 2026-12-28

## Context

The time rule of the per-shard clock (a time is stamped on the shard that stores it, or derived from a time that same shard returned) is only proved if the catalogue runs on shards that read different times. With four shard clocks 600 s apart 331 of the 491 catalogue tests failed: fixtures took the time of a call from the test clock or from the `now` of the home shard and sent it, as an absolute, to the shard that holds the call.

## Decision

The sharded memory vehicle has a run with four shards whose clocks are `APART_SECS` apart (`four_shards_with_clocks_apart`). A factory that says `clocks_apart` makes the sample calls take, as the time they were admitted at, the time their admission answered, so that every deadline, wait and retry time a test sends is derived from a time the shard of the call returned. The home shard and the shard of the sample calls read the clock the tests move, because the catalogue says the times of a call and of the home shard (`now`, contracts, registrations) in that clock; the other shards read clocks 600 s, 1 200 s apart from it. The home shard and the shard of the sample calls read one clock, so the run does not exercise the divergence between the shard of a call and the home shard: the core's pair of a call's shard time against `backend_now` is skew-tested only by the entries of the catalogue that skew one clock (the deadline passes on the shard of the call while the home shard lags, and the reverse). What the run proves is that no other shard is sent a time the shard of the call did not return.

Eleven tests keep a call under an idempotency key, which lives on the shard of its key, and set the clock the tests move to times that call's shard stamped. They are listed by name in the factory's `deferred` list (counted as run, and checked to name tests of the catalogue) until the tests set a clock per call. Fixing them was a fixture matter, never a fault of the Backend.

An audit of `ostrel-core` found no absolute that crosses shards: admission sends a timeout and keeps the times of the answer. Its timers (queue expiry, retry timers, waiters) compare the times of a call with `backend_now`, the node's estimate of the home shard's time, so that with shards whose clocks are far apart a timer may wake early or late; the Backend decides every transition on its own shard and answers stale, so no call is mis-ended. A node that reads the offset of the shard of a call is left to the change that wires several shards into the node.

## Consequences

The full catalogue is green with shards minutes apart, except the listed eleven. The factory that closes the eleven removes the list.
