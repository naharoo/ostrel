# 0711. The contract expressions that read a request are compiled once per text and request type, and a pipeline is given the cache

- Status: Accepted
- Date: 2026-12-18

## Context

A call compiled its op's `authz.call` rule (which also probes it with the default request) and its group target expression at every admission, because both read the request type, so the compiler's own memo (which keeps only the programs of environments that read no request schema) does not hold them.

## Decision

- **A cache of programs keyed by the expression's text and the request type** (`ProgramCache`, as `CallRuleCache` and `GroupTargetCache`, in `ostrel-auth`). A request type is a message descriptor of a revision's pool, so a revision that changes the type compiles anew and two request types never share a program; two ops of one revision whose rule text and request type are equal share one program, which depends on neither op.
- **Bounded as a working set.** At most 4 096 distinct keys are kept, the bound of the compiler's own memo. Every push of a package makes a descriptor pool of its own, so a revision's programs are never looked up again once it is superseded, and each keeps its pool alive: a bound that stops caching when it is first reached would turn off the cache of a long-lived node for good. When the cache is full it drops the programs nothing used since it last made room (a use gives a program a second chance), and drops all of them only if every one was used; the program that needed the room is kept. A pool cannot be held weakly (`DescriptorPool` offers no weak reference, and the compiled program holds its request type), so use is the measure of liveness. Every call holds the program it evaluates by `Arc`, so nothing in use is ever freed under it.
- **An expression that does not compile is never kept**, so each call it governs is refused alike, by the same error.
- **A pipeline caches only if it is given a cache** (`caching_programs_in`, `caching_targets_in`); the node gives its one pipeline both. A pipeline without one compiles at every call, as before, so a test that does not ask for the cache sees no change.
- **Expressions of the cluster config** (the defaults, which read no request) are not cached here: they are compiled once, at config load.

## Consequences

An old revision's descriptor pool stays alive until the cache next makes room after the revision stopped being used, so at most as many pools as the bound, and none for good. When every kept program was used and a new one needs room, all are dropped and the working set compiles anew once. Two concurrent first calls of one revision may both compile; one result is kept and both evaluate it.

## Alternatives considered

- Keying by contract revision and op: the admission's policy does not carry the revision number, and the descriptor is what the program depends on.
- A strict least-recently-used order: the second chance gives the same working set without a list touched on every call; the cost of clearing a cache whose every program is in use is one compile each.
- Never evicting (the first form of this decision): a node under ongoing pushes stops caching for good and pins up to 4 096 superseded pools.
