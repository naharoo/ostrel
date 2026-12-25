# Deferred work

What is left out on purpose lives in [GitHub issues labelled `deferred`](https://github.com/naharoo/ostrel/issues?q=is%3Aissue%20label%3Adeferred), one issue per item, each with the four parts a deferral names: what is missing, why it waits, who takes it, and what waiting costs. **A change that defers something opens its issue in the same change**; the change that does the work closes it (`Closes #n`). An issue closed by a decision instead of by the work cites the ADR that records the stance.

This file stays as the stable address the ADRs and older documents cite. The register's rows moved to the issues below, under the headings they had.

## Proving a published package, not only an installed one

The published test kits are run, not only loaded: [#111](https://github.com/naharoo/ostrel/issues/111).

## The released image as a node

`ostrel serve` on the image the registry serves: [#112](https://github.com/naharoo/ostrel/issues/112). A consumer on a host that is not Linux: [#113](https://github.com/naharoo/ostrel/issues/113).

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

The rest: `StreamForward::pass` takes a `Cause` it no longer reads: [#126](https://github.com/naharoo/ostrel/issues/126). A Postgres primary-failover end-to-end scenario: [#127](https://github.com/naharoo/ostrel/issues/127). A Postgres restart in the middle of a call as a scenario: [#135](https://github.com/naharoo/ostrel/issues/135). No index serves the quota sweep: [#132](https://github.com/naharoo/ostrel/issues/132). The notification inbox is written three times: [#134](https://github.com/naharoo/ostrel/issues/134).

## More than one Backend engine thread

[#121](https://github.com/naharoo/ostrel/issues/121).
