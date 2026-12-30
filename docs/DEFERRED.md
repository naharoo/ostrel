# Deferred work

What is left out on purpose lives in [GitHub issues labelled `deferred`](https://github.com/naharoo/ostrel/issues?q=is%3Aissue%20label%3Adeferred), one issue per item, each with the four parts a deferral names: what is missing, why it waits, who takes it, and what waiting costs. **A change that defers something opens its issue in the same change**; the change that does the work closes it (`Closes #n`). An issue closed by a decision instead of by the work cites the ADR that records the stance.

This file stays as the stable address the ADRs and older documents cite. The register's rows moved to the issues below, under the headings they had.

## Proving a published package, not only an installed one

Built: after every tag the published test kits start a node and `ostrel serve` runs on the image the registry serves ([ADR 1571](adr/1571-the-post-tag-checks-run-ostrel-serve-on-the-image-the-registry-serves-and-start-a-node-through-each-test-kit-as-its-registry-serves-it.md)). The issues [#111](https://github.com/naharoo/ostrel/issues/111) and [#112](https://github.com/naharoo/ostrel/issues/112) close when the first tag after it has run both.

## The released image as a node

A consumer on a host that is not Linux: [#113](https://github.com/naharoo/ostrel/issues/113).

## The Java build resolves Maven Central with no mirror

[#114](https://github.com/naharoo/ostrel/issues/114).

## What waits for one AWS run

One benchmark run on the deployed environment, at the first tag after this delivery: the reset against real nodes, the four in-process benchmarks under the `bench-runner` ACL on a real Valkey, and the PgBouncer deployment on AWS for the Postgres bench record ([#163](https://github.com/naharoo/ostrel/issues/163)).

## The contract options as a buf module

[#120](https://github.com/naharoo/ostrel/issues/120).

## What the Postgres Backend leaves out (M12)

[M12](milestones/M12.md) measured and tested the Postgres Backend without these, one issue each.

A Postgres primary-failover end-to-end scenario: [#127](https://github.com/naharoo/ostrel/issues/127).

## What the closing of the adapter's windows leaves out

The Postgres adapter's window of one transaction that the closing of four of them left: a claimer that passes a queued sibling branch while a dispatch, completion, resolution, cancel, progress report or wait holds the call row, or while a claim that held it rolls back, is woken only by its poll, because only a committed claim sends the wake ([#160](https://github.com/naharoo/ostrel/issues/160)).

## What M14 leaves out

[M14](milestones/M14.md) measured and built the sharded Backend without these, one issue each.

The sweep's findings: the p99 added latency of a lone call, whose rise with the shards has no identified cause ([#145](https://github.com/naharoo/ostrel/issues/145)). What held the rate at N=2 and N=4 is recorded as hypotheses in [`deferrals-research.md`](benchmarks/deferrals-research.md); reading the seat-refusal metric against them is [#166](https://github.com/naharoo/ostrel/issues/166).

The Backend: a per-shard clock offset in the node, so that its timers compare the times of a call with the time of the call's shard ([ADR 1577](adr/1577-a-test-of-the-catalogue-sets-the-clock-of-the-shard-that-holds-its-call-and-the-node-keeps-the-clock-of-the-home-shard-until-m15.md), [#150](https://github.com/naharoo/ostrel/issues/150)); the eleven keyed-call catalogue tests of the shards-apart run are closed.

The node and its tests: the e2e scenarios that advance the clock before a watch is live ([#158](https://github.com/naharoo/ostrel/issues/158)).
