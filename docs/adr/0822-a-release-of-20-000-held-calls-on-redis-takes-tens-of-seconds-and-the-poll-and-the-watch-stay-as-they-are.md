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
- the shipped code, three runs: 19 397 held, the last result 23.0 s after the release, 2 584 channels; 20 000 held,
  28.2 s, 2 745 channels; 20 000 held, 25.6 s, 2 784 channels. Every call opened in each run delivered its result.

The first run stopped opening in its 194th batch of 100 because one call got no frame within the harness's 10 s bound
(`open_one` in `ostrel-bench` waits for `Accepted` after it writes the header). The node sends `Accepted` only once
the call is admitted, and its first keepalive comes 30 s later, so that bound covers the new connection, the node's
accept and the admission on Redis, with nothing in between to show which of them was slow. The run logged no
warning or error from the node beyond the two at its start, and sampled neither the node's CPU nor the harness's at
that moment, so the stall is not attributed: it may be the node under 19 000 open connections on 2 CPUs (about
2.3 GiB resident by then), or the machine (the Docker VM holds the node, Redis with up to 3 GiB and the harness). It
was not investigated further.

## Decision

- The release of 20 000 held calls on Redis is measured at 23 to 28 s on the shipped code, not minutes, and nothing
  more is built for it: the poll of a held party and its call watch stay as they are.
- The row of `DEFERRED.md` is deleted on that measurement. The shipped code held 20 000 calls in two runs of three;
  the repository does not claim it holds them on every run, and the stall of the third is unexplained.

## Consequences

A gated population of about 20 000 calls on one node is released in under half a minute on this Redis.
`--only connections --connections 20000` is the benchmark that would show a regression, and a run that stops short
says which frame did not arrive.
