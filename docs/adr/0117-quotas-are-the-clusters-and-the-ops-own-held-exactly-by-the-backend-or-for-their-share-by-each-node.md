# 0117. Quotas are the cluster's and the op's own, held exactly by the Backend or for their share by each node

- Status: Accepted
- Date: 2026-12-06

## Context

The Backend enforces GCRA rate and concurrency slots exactly inside `admit` ([§26](../spec/26-quotas-capacity.md), conformance F18–F23, F146–F149, F155, F160, F178), and until now the core refused every op that had a quota. [§26](../spec/26-quotas-capacity.md) leaves to the core which quotas apply to a call, the key each is held under, the local mode, and what a throttle is waited out against.

## Decision

**Which quotas apply.** The cluster's quotas whose globs match the op, in config order, then the op's own, in contract order. Config load refuses a name used twice in the config and the contract push refuses one used twice in an op; a cluster quota and an op quota of one name apply to one call only at call time, which refuses it `REJECTED/POLICY_INVALID`. Terms no limiter can hold (a rate that is not above zero or is above one call per microsecond, a burst that spans more than a year at its rate, a zero burst or limit, an unknown kind or mode) are refused by `config check` and a node's startup for the cluster's quotas, at the config key, and by the call for an op's own, which only the contract carries. One module owns the rule (`quotas::definition`, which `config check` calls through `cluster_definition`). Only the clash of a cluster quota with an op's own of the same name cannot be known before a call, since globs and contracts change separately: the call is the place that refuses it, and its test is `a_quota_the_cluster_and_the_op_both_name_makes_the_policy_invalid_and_writes_nothing`.

**The counter.** A cluster quota is counted once for every op it applies to. An op's own quota is counted under its op: its name for the hash is `op_id || 0x00 || name`, because the registry makes names unique per op only and two ops with a quota of one name and different limits must not share a counter.

**The key.** The quota's CEL expression is evaluated for the call with `client`, `user`, `tenant`, `op` and `now`, and `request` where the quota is the op's own (a cluster quota is written without the op's request type, as `group_selection.target` of a cluster default is). An empty key leaves the quota out of the call, which is how a quota keyed by who calls leaves out a party nobody identified. An expression that fails to evaluate rejects the call `INVALID_ARGUMENT`; so does `user.subject` while no user token exists, since user tokens arrive with the HTTP edge.

**Exact mode.** The core sends the exact quotas in `NewCall.quotas`, keyed by `sha256(name || 0x00 || key)`. `Throttled` ends the call `THROTTLED`, executed `NO`, with the Backend's `retry_after` and no call record, and the admission retry of [ADR 0114](0114-the-node-retries-an-admission-until-the-calls-deadline-where-the-policy-retries-throttled-or-unavailable.md) waits it out where the policy lists `THROTTLED`. The core decides nothing the Backend re-checks: that a throttled admit writes nothing and consumes nothing is F21, that an attach consumes rate and no slot is F23, that a slot is held for the life of the call and pruned and never released by time is F19, F20, F155, F160 and F178, and that a lost answer consumes a quota once is F148.

**Local mode.** A node holds its share of a local quota: the rate divided by N, the burst divided by N and rounded **down** to at least one, the concurrency limit divided by N and rounded up, N being the live nodes `nodes()` lists, read when an admission needs it and never more than ten seconds old (a reading from the future of the node's clock is stale), kept when a read fails, one until a read succeeds and when the Backend lists none. A share never passes the quota's burst except where the burst is smaller than N and every node admits one; the concurrency limit may be passed by what rounding up adds; both may be passed while N is stale. A share the node cannot hold (a burst of one at a rate so low that N intervals span more than a year) ends the call `REJECTED/POLICY_INVALID`, is never retried and consumes nothing. The GCRA arithmetic is the Backend's own `RateTerms`, so the two modes cannot disagree. A call takes what it needs of every local quota or nothing; rates are checked before slots, as in exact mode.

What a call took is its own until its admission is answered. The ledger keeps, per call, the arrival it made at each rate key and the slots it holds, and a call id sent again takes nothing it already holds. The arrival time of a key is its arrivals folded in order, so a call's rate is given back exactly, whatever other calls took since, and the others keep the time they alone make. The node gives a call's local share back when the Backend throttled it or proved it never admitted it, gives back only the slots when the call attached or conflicted (it still spent its rate), and keeps everything when its admission may have run, until the call's deadline has passed. A local slot counts while its call exists and is not terminal: when the quota is at its limit the node reads the records of the holders whose admission is over, drops the missing and the terminal ones, keeps one it cannot read, and never touches a slot whose admission is in flight. The state is in the node's memory, so a restart forgets it, which is part of the bound a local quota documents.

**The sweep.** `Quotas` joins the sweeps of the core loop.

**Throttle waits.** The admission retry waits on the node's own clock, so a quota whose interval is far longer than a call's time cannot be waited out by moving the Backend's manual clock while the call waits; its end-to-end scenarios use an interval of seconds.

**The flake of the retry scenarios.** A dispatch with no wait ends `OVERLOADED` where the group advertises no credit, and a registration advertises the credits it held at its last heartbeat, so a heartbeat between the claim of the only credit and the grant that returns it advertises zero. The spec says so and the product is unchanged; the scenarios that retry on one responder register it with room for the retry.

## Consequences

An op with quotas is served, its calls are throttled exactly or by share, and the node sweeps what the Backend leaves. A cluster's quotas can be written for an op without a contract change; an op's own quotas are pinned by the core's unit tests and not yet end to end, because the example contracts of the end-to-end suite carry none. A local quota is approximate by design and a node that restarts forgets its share.

## Alternatives considered

- **A node-wide refresh task for N.** Rejected: a read when an admission needs it is never staler than ten seconds, costs nothing while no local quota exists and needs no task to own.
- **Releasing local slots by a timer.** Rejected: [§26.2](../spec/26-quotas-capacity.md) forbids time-based expiry because a call may outlive its deadline while stopping.
- **A cluster quota overriding an op quota of the same name.** Rejected: it hides a limit; a call whose limits contradict each other is refused where it is read.
