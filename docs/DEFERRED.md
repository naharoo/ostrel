# Deferred work

What is left out on purpose lives in [GitHub issues labelled `deferred`](https://github.com/naharoo/ostrel/issues?q=is%3Aissue%20label%3Adeferred), one issue per item, each with the four parts a deferral names: what is missing, why it waits, who takes it, and what waiting costs. **A change that defers something opens its issue in the same change**; the change that does the work closes it (`Closes #n`). An issue closed by a decision instead of by the work cites the ADR that records the stance.

This file stays as the stable address the ADRs and older documents cite. The register's rows moved to the issues below, under the headings they had.

## Proving a published package, not only an installed one

Built: after every tag the published test kits start a node and `ostrel serve` runs on the image the registry serves ([ADR 1570](adr/1570-the-post-tag-checks-run-ostrel-serve-on-the-image-the-registry-serves-and-start-a-node-through-each-test-kit-as-its-registry-serves-it.md)). The issues [#111](https://github.com/naharoo/ostrel/issues/111) and [#112](https://github.com/naharoo/ostrel/issues/112) close when the first tag after it has run both.

## The released image as a node

A consumer on a host that is not Linux: [#113](https://github.com/naharoo/ostrel/issues/113).

## The Java build resolves Maven Central with no mirror

[#114](https://github.com/naharoo/ostrel/issues/114).

## The deprecation warning is not observed in the conformance vocabulary

[#115](https://github.com/naharoo/ostrel/issues/115).

## Deleting `docs/milestones/` when the roadmap is delivered

[#116](https://github.com/naharoo/ostrel/issues/116).

## The reset and the in-process benchmarks on the deployed environment (M11a)

A reset that really replaces the nodes, run against real nodes: [#117](https://github.com/naharoo/ostrel/issues/117). The four in-process benchmarks under the `bench-runner` ACL on a real Valkey: [#118](https://github.com/naharoo/ostrel/issues/118).

## A node container a failed run leaves behind

[#119](https://github.com/naharoo/ostrel/issues/119).

## The contract options as a buf module

[#120](https://github.com/naharoo/ostrel/issues/120).

## What the Postgres Backend leaves out (M12)

[M12](milestones/M12.md) measured and tested the Postgres Backend without these, one issue each.

The bench record: a PgBouncer deployment on AWS: [#123](https://github.com/naharoo/ostrel/issues/123). The `decomposition` benchmark on Postgres: [#124](https://github.com/naharoo/ostrel/issues/124). The `slow-backend` benchmark at `--backend-latency-ms 5` on Postgres: [#125](https://github.com/naharoo/ostrel/issues/125).

The adapter's windows, each the length of one transaction: the branches of one Broadcast claimed over several polls: [#128](https://github.com/naharoo/ostrel/issues/128). A heartbeat batch's lock window passes a queued attempt over: [#129](https://github.com/naharoo/ostrel/issues/129). An invocation queued late can be missed by a chain of claims: [#130](https://github.com/naharoo/ostrel/issues/130). A claim row pruned at the edge of the replay window: [#131](https://github.com/naharoo/ostrel/issues/131). An audit listing's oldest edge while appends overlap: [#133](https://github.com/naharoo/ostrel/issues/133).

The rest: A Postgres primary-failover end-to-end scenario: [#127](https://github.com/naharoo/ostrel/issues/127). A Postgres restart in the middle of a call as a scenario: [#135](https://github.com/naharoo/ostrel/issues/135). No index serves the quota sweep: [#132](https://github.com/naharoo/ostrel/issues/132). The notification inbox is written three times: [#134](https://github.com/naharoo/ostrel/issues/134).

## More than one Backend engine thread

[#121](https://github.com/naharoo/ostrel/issues/121).

## What M14 leaves out

[M14](milestones/M14.md) measured and built the sharded Backend without these, one issue each.

The sweep's findings: the node's CPU per call, which keeps 5 000 unary calls/s out of reach on 2 CPUs ([#144](https://github.com/naharoo/ostrel/issues/144)). The p99 added latency of a lone call, whose rise with the shards has no identified cause ([#145](https://github.com/naharoo/ostrel/issues/145)). What held the rate at N=2 and N=4 ([#146](https://github.com/naharoo/ostrel/issues/146)). Whether the one-shard path regressed against the M13 record ([#148](https://github.com/naharoo/ostrel/issues/148)). The harness's label of the 256-in-flight line ([#147](https://github.com/naharoo/ostrel/issues/147)).

The Backend: a contract deletion can leave a live call of its contract, [ADR 1514](adr/1514-a-contract-deletion-is-decided-by-the-home-shard-before-the-use-of-its-ops-is-looked-at.md) ([#149](https://github.com/naharoo/ostrel/issues/149)). Eleven keyed-call catalogue tests on the shards-apart run, and a per-shard clock offset in the node, [ADR 1515](adr/1515-the-catalogue-runs-on-shards-whose-clocks-are-apart-with-the-keyed-calls-listed-as-deferred.md) ([#150](https://github.com/naharoo/ostrel/issues/150)). Router tests of a claim continuation and of the sweep rotation ([#151](https://github.com/naharoo/ostrel/issues/151)). Resharding ([#154](https://github.com/naharoo/ostrel/issues/154)). Per-shard options and Sentinel per shard ([#156](https://github.com/naharoo/ostrel/issues/156)).

The node and its tests: per-shard series for the calls of a node ([#152](https://github.com/naharoo/ostrel/issues/152)). Probing the shards concurrently ([#155](https://github.com/naharoo/ostrel/issues/155)). A node-level end-to-end of N Redis shards ([#153](https://github.com/naharoo/ostrel/issues/153)). A core dispatch test with one shard down ([#157](https://github.com/naharoo/ostrel/issues/157)). The e2e scenarios that advance the clock before a watch is live ([#158](https://github.com/naharoo/ostrel/issues/158)).
