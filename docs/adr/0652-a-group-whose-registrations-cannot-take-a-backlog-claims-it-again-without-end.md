# 0652. A group whose registrations cannot take a backlog claims it again without end

- Status: Accepted. Amended by [0703](0703-an-unfinished-claim-that-goes-on-from-the-wake-of-an-unfinished-claim-wakes-no-one.md) and [0821](0821-the-claim-herd-of-a-group-that-cannot-take-its-backlog-ends-and-the-structural-fix-the-row-asked-for-is-not-built.md)
- Date: 2026-12-18

## Context

Work package 7d measured the wake of a registration behind a backlog of invocations that no registration of its
group may take. The first rig was wrong (it never followed a claim's continuation), and review asked whether the
product has the defect the broken rig hid: a herd of claims that does not stop. The corrected rig
(`--only herd`, `crates/ostrel-bench/src/herd.rs`) enrolls registrations of one group in the node's own
`QueueWakes`, gives each a credit, lets each claim as a Session's loop does (every claim goes on from the
continuation of the one before; every claim is reported to the wake as `Took`, `Unfinished`, `PassedOver` or
`TookNothing`) and **enqueues nothing takeable after the backlog is in place**. It counts the claim scripts per
second, and what Redis itself counted over the window (`INFO commandstats` scripts and CPU). Redis on 2 CPUs
(`docs/benchmarks/m7.md` has the commands, three runs of each cell).

## Finding

The claim herd **does not stop** with ten or more registrations in the group behind a backlog of 300 or more
passed-over invocations, once started by one claim of a credited registration or by one invocation queued for
another group:

| backlog | registrations | claim scripts in 10 s (3 runs) | Redis script time in 10 s | after 2 minutes |
|---|---|---|---|---|
| 300 | 10 | 8059-8263 | 9.66-9.70 s | 91 929-93 677 scripts in 120 s, no decay, 116 s of script time |
| 300 | 100 | 7927-8073 | 9.67-9.71 s | not run |
| 1 000 | 10 | 5183-5218 | 9.96-9.98 s | not run |
| 1 000 | 100 | 5318-5353 | 10.35-10.39 s | not run |

That is one Redis script thread busy for all of the window, with nothing enqueued. Stopped cases, same rig: one
registration (2 scripts behind 300, 4 behind 1 000); two registrations (4 to 8 behind 300, 8 to 40 behind 1 000);
any number behind 100 (a claim reads 256 entries, so it never stops at the bound). Between two and ten
registrations the threshold was not located. With ten registrations and 300 entries the Redis CPU used is 9.7 to
9.8 s in 10 s, so a Redis that serves anything else is competing with it. An enqueue of one takeable invocation
behind 1 000 entries is taken after 106 to 114 ms (the hold of a wake) and the wake never settles (more than 15 900
claim scripts in 30 s).

## Root

A claim that stops at the bound answers a continuation and the registration's outcome is `Unfinished`, which wakes
the next registration of its group (`end` in `queue_wakes.rs`). A woken registration starts at the head of the
queue, because the Backend keeps no cursor ([ADR 0196](0196-a-claim-starts-at-the-head-of-every-queue-unless-its-request-carries-a-continuation.md)).
Behind a backlog it cannot take, every chain of claims reads the whole backlog and ends in about N/256 `Unfinished`
claims, each of which wakes another registration that starts a chain of its own. A registration that is claiming
holds the wake as `again` and claims again from the head when its claim ends; a wake is held by at most one
registration, but there are as many chains as there are idle or claiming registrations, and each chain re-creates
the wakes that start the others. The chain's last claim reaches the end of the queue and wakes no one, so the
herd stays alive only while the chains overlap: with one or two registrations they cannot, with ten they do.

Trigger: a group of at least about ten credited registrations, an op whose unassigned or group queue holds 257 or
more invocations that the group cannot take (another group's `allowed_groups`, or an avoided Session), and one wake
(any enqueue to that op's queue channels, or a first claim). Nothing else is needed; no further enqueue sustains it.

## Decision

**Not fixed in M7.** A fix is a change of the queue's structure (an index of what a group may take, a queue per
group, or a cursor that does not starve what is behind it, which ADR 0196 rejected for a reason that stands), and
that is a redesign of the Backend's queues. It is recorded as a row of `DEFERRED.md` owned by the maintainer and
as a headline of the work package's pull request. A cheaper mitigation the maintainer may prefer, not built and not
measured: an `Unfinished` claim that is itself the continuation of a chain woken by another `Unfinished` wakes no
one, so a herd cannot feed itself.

## Consequences

- The earlier numbers in `docs/benchmarks/m7.md` and [ADR 0648](0648-the-measurements-of-m7d-that-said-not-to-change-the-code.md)
  for a wake behind a backlog (57 to 70 ms, 2 to 23 claim scripts, growing with each enqueue) came from the rig
  and are withdrawn; the product's behaviour is the table above.
- Waiting costs a Redis whose script thread is busy for as long as such a backlog exists, for every deployment
  that has an op with a backlog one group cannot take and a group of ten registrations.
