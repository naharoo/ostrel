# 0711. The contract expressions that read a request are compiled once per text and request type, and a pipeline is given the cache

- Status: Accepted
- Date: 2026-12-18

## Context

A call compiled its op's `authz.call` rule (which also probes it with the default request) and its group target expression at every admission, because both read the request type, so the compiler's own memo (which keeps only the programs of environments that read no request schema) does not hold them.

## Decision

- **A cache of programs keyed by the expression's text and the request type** (`ProgramCache`, as `CallRuleCache` and `GroupTargetCache`, in `ostrel-auth`). A request type is a message descriptor of a revision's pool, so a revision that changes the type compiles anew and two request types never share a program; two ops of one revision whose rule text and request type are equal share one program, which depends on neither op.
- **Bounded, never evicting.** The first 4 096 distinct keys are kept, the bound of the compiler's own memo; a program beyond it is compiled for the call that needs it and dropped. Every call holds the program it evaluates by `Arc`, so nothing in use is ever freed under it.
- **An expression that does not compile is never kept**, so each call it governs is refused alike, by the same error.
- **A pipeline caches only if it is given a cache** (`caching_programs_in`, `caching_targets_in`); the node gives its one pipeline both. A pipeline without one compiles at every call, as before, so a test that does not ask for the cache sees no change.
- **Expressions of the cluster config** (the defaults, which read no request) are not cached here: they are compiled once, at config load.

## Consequences

An old revision's descriptor pool stays alive while a program compiled against it is among the first 4 096 kept. Two concurrent first calls of one revision may both compile; one result is kept.

## Alternatives considered

- Keying by contract revision and op: the admission's policy does not carry the revision number, and the descriptor is what the program depends on.
- Evicting the least recently used: a program in use is held by `Arc` either way, and an eviction policy buys a bound that the revisions a node serves do not need.
