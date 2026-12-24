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

[M12](milestones/M12.md) measures and tests the Postgres Backend without these three.

| What is missing | Why it waits | Who takes it | What waiting costs |
|---|---|---|---|
| **A PgBouncer deployment on AWS.** The bench environment's RDS cells are reached directly; the polling-only and pooled figures exist only from the local rig. | A pooler on AWS is a host or service of its own in the bench environment, and M12's record is a local one; the choice of where it runs is the maintainer's. | The maintainer, after M12, as a change to `deploy/bench/aws`. | The pooled, polling-only figures are measured on a laptop's Docker VM only, over no real network. |
| **The `decomposition` benchmark on Postgres.** `ostrel-bench`'s decomposition reads a node's `/proc` and is written for a Redis Backend; the M12 rig runs every other benchmark on Postgres. | What the decomposition would read from Postgres (`pg_stat_statements` counts statements, not the steps of a function) has to be designed before it is built. | Whoever next touches the decomposition benchmark of `ostrel-bench`. | A reader of the record cannot see where on Postgres a call's time goes, beyond the Backend's total. |
| **A Postgres primary-failover end-to-end scenario.** The Redis failover scenarios promote a replica and read what survived; none does so for Postgres, and [§21a.1](spec/21a-backend-postgres.md) states the survival rule without a scenario that proves it. | A scenario needs a primary and a standby with a promotion the test controls, which the Postgres harness of M12 does not provide; a Postgres restart in the middle of a call is covered. | The maintainer. | The rule that a call survives a failover when its writes were replicated is documented and not exercised; a defect in the multi-host URL's reconnection would be found by the first user who fails over. |
| **The Postgres Backend methods not built yet: the call status, results, the streams, the expiry claims, the remaining sweeps, notifications, key wrapping and audit.** The adapter answers each with an honest NotImplemented error, as it does `forget_status_facts`, which the call-status sweep tests need. About 49 catalogue tests wait for them (those that claim expired entries, subscribe, read a result, sweep, read the call status or the branch results; among them f157, f432, f83, f172 and f233, which needs `branch_results`). | The later stages build the expiry claims, results and sweeps. | The later M12 stages, each with its own methods; they put the waiting tests back on the lists of the conformance run. | Opening Postgres from the composition root stays unavailable until then. |
| **Postgres claim rows are not pruned when their call ends.** A call that ends leaves the rows of its claims until the call row expires. | Pruning belongs with the expiry sweeps, which delete by the expiry rows the completion now writes. | The Postgres expiry stage. | Claim rows are small and bounded by the call's retention; the table grows until that stage. |
| **The claim records the Postgres Backend keeps for a claim sent again are never removed.** `claims` holds one row for each claim id, answered as the first send was while the replay window lasts and read as absent after it; nothing deletes the row once the window has passed (the Redis Backend lets the key expire). | The sweeps are a later M12 stage; the row is small and a read never sees one past its window. | The M12 stage that builds the remaining sweeps: it deletes the rows of `claims` whose window has passed, in batches, as it does for the other tables. | `claims` grows by one row for each claim made until the sweep exists: a cluster that claims continuously grows the table without bound. |
| **Two claimers do not claim the branches of one Broadcast call at once.** A claim locks the call row of the invocation it takes and passes the invocation of a call whose row another transaction holds, so the invocation of the sibling branch of a Broadcast in another group is passed by a claimer that arrives while the first claim is open, and that claim answers without it until the next poll or notification. | The lock that keeps two claimers from taking one invocation is on the call row, which the branches of a Broadcast share, and a lock on the invocation row alone would let two claimers wait for call rows in opposite orders; the cost is one lost wake-up that the poll fallback repairs. | Whoever measures Broadcast claims on Postgres. | A Broadcast to many groups is claimed over several polls instead of one notification when its groups claim in the same instant. |
| **A heartbeat batch locks every call row it names for the whole batch.** `progress_attempts` takes the call rows of all its entries `FOR UPDATE` in the order of their ids, whether an entry only renews a lease or also reports progress, so a claim that meets one of those calls meanwhile passes it over (a held-open test pins it) and takes it on its next round. The Redis and memory Backends run a heartbeat as one step with no such window. | Taking a call row only for an entry that reports progress and the attempt row alone for a renewal adds attempt rows to the lock order across calls and needs a proof that no cycle forms; the window is the length of one batch's transaction and a batch ends before the next is due. | Whoever measures heartbeat load against claims on Postgres. | A queued attempt of a call whose other attempt is heartbeating can wait one extra claim round when its claim lands inside a batch. |
| **An invocation queued late can be missed by a chain of claims already past its time.** The Postgres Backend stamps an invocation with the start time of its dispatch's transaction, so a dispatch that waited for its call row commits an invocation older than entries a continuation chain has passed; that chain reads on from where it left each queue and does not return to it. The Redis and memory Backends stamp it inside the step that queues it and have no such window. | Closing it needs an enqueue order that follows commit order, which a sequence does not give and a lock on every dispatch of an op would cost; the effect is one delayed delivery inside a chain, repaired by the next claim that starts from the head. | Whoever measures deep queues under a dispatch storm on Postgres. | A chain of continuations over a queue deeper than the pass bound can hand an invocation to a later chain instead of itself. |
| **The Postgres Backend methods other than `now`, `layout_version` and `migrate`.** The foundation stubs the rest with an honest NotImplemented error, as do `lose_call` and `forget_status_facts`. | The later stages build the calls, the dispatch and the sweeps; the foundation is the crate, the settings, TLS, the pool and the migration. | The later M12 stages, each with its own methods; they add the test-support methods the way the Redis adapter does. | Opening Postgres from the composition root stays unavailable until then. |

## More than one Backend engine thread

[#121](https://github.com/naharoo/ostrel/issues/121).
