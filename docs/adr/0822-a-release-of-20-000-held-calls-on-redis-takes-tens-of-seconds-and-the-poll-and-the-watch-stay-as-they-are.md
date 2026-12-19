# 0822. A release of 20 000 held calls on Redis takes tens of seconds, and the poll and the watch stay as they are

- Status: Accepted
- Date: 2026-12-19

## Context

The row of `DEFERRED.md` said that releasing 20 000 held calls takes about seven minutes on Redis
([`benchmarks/m2-5.md`](../benchmarks/m2-5.md), [`benchmarks/m3.md`](../benchmarks/m3.md): about 375 and 430 s on the
`ostrel` binary), from the poll load of the held parties, and named what would move it: a subscription that does not
serialise ([ADR 0704](0704-a-change-to-the-channels-of-the-redis-pubsub-connections-takes-the-turn-of-each-connection-it-names-not-one-turn-of-the-node.md))
and a smaller read than the whole record
([ADR 0710](0710-a-party-waiting-on-a-call-reads-its-status-and-the-redis-admission-stores-the-facts-of-it-as-fields.md)),
both built in M8 and not measured.

Measured in M8 ([`benchmarks/m8.md`](../benchmarks/m8.md), "Held connections", `--only connections`, Redis on 2 CPUs,
the node with `ulimit -n 100000` and the listener's limit raised to the count asked, one run each, a capacity and not
a latency):

- the node before M8 (`4f1541cb`): 20 000 held, the last result 43.4 s after the release, 3 563 pub/sub channels;
- the shipped code, two runs: 20 000 held, the last result 28.2 s after the release, 2 745 channels; and 19 397
  held, the last result 23.0 s after the release, 2 584 channels, where the harness stopped opening because the next
  frame of a stream did not arrive within its 10 s bound. Why that run stopped short was not examined.

## Decision

- The release of 20 000 held calls on Redis is measured at 23 to 28 s on the shipped code, not minutes, and nothing
  more is built for it: the poll of a held party and its call watch stay as they are.
- The row of `DEFERRED.md` is deleted on that measurement. The repository does not claim that the shipped code holds
  20 000 calls on every run: one run of two stopped at 19 397.

## Consequences

A gated population of about 20 000 calls on one node is released in under half a minute on this Redis.
`--only connections --connections 20000` is the benchmark that would show a regression, and a run that stops short
says which frame did not arrive.
