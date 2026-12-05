# 0050. Conformance harness and fault injection

- Status: Accepted; amended by [0052](0052-contracts-nodes-and-membership-in-the-backend.md)
- Date: 2026-12-03

## Context

[§19.6](../spec/19-backend-abstraction.md) makes the conformance suite the contract of the `Backend` port: it lives in `ostrel-backend`, every adapter runs it from its own tests, it controls Backend time, and it injects faults (dropped notifications, a node dying between claim and transition, duplicate method invocations, unavailability for N calls). It sketches the entry point as `pub async fn run_conformance<B: BackendFactory>(factory)`. [Appendix F](../spec/f-conformance-catalogue.md) and [`TESTING.md`](../TESTING.md) require one test per catalogue code, named with that code, and `just conformance` selects the suite with the nextest filter `test(/conformance/)`. [§20](../spec/20-backend-memory.md) describes the in-memory Backend's state behind one `parking_lot::Mutex` [SD].

## Decision

**Where the suite lives.** `ostrel_backend::conformance` is a public module behind the cargo feature `conformance`. Adapters enable the feature through their dev-dependency on `ostrel-backend`, so the suite, its fixture and its fault injection are built for tests and never for a product build.

**Entry point.** An adapter invokes `ostrel_backend::run_conformance!(factory)` once in an integration test. The macro expands to a module `conformance` holding one `#[tokio::test]` per catalogue code (`conformance::f1_now_is_monotonic_non_decreasing`, …), each calling the public `async fn` of the same name with the factory. One test per code gives one result, one filter target and one process per catalogue entry, which a single `run_conformance` function running every test in sequence cannot. A work package adding a catalogue test adds its `fN_…` function and one entry in the macro. The macro needs `tokio` with `rt` and `macros` as a dev-dependency of the invoking crate.

**Factory and fixture.** `BackendFactory::create(&self, clock: Arc<ManualClock>)` returns a future of a new Backend without state, or a `BoxError`. Every catalogue test builds a `ConformanceFixture`: a new `ManualClock` starting at 2026-01-01T00:00:00Z (a fixed, realistic time away from zero), a new Backend from the factory reading that clock, and the Backend wrapped in a `FaultyBackend`. A failing factory fails the test with `ConformanceError::Factory`. The memory Backend uses the clock as its `Clock`; the Redis adapter's `test-clock` mode will pass the clock's reading to its scripts. Either way a test moves Backend time only through the fixture clock.

**Fault injection is a decorator.** `FaultyBackend<B: Backend>` implements `Backend` by forwarding to `B` through its `Faults`:

- `make_unavailable(n)`: the next `n` calls fail with `BackendError::NotExecuted` whose source is `InjectedFault::Unavailable`, without reaching the wrapped Backend.
- `duplicate(n)`: the next `n` calls that reach the wrapped Backend execute twice and return the second result, as a network retry after a lost reply does.
- `drop_claims(n)`: the next `n` successful `claim_invocations` or `claim_expired` calls execute and return nothing, as if the claiming node died before acting on its claim.
- `drop_notifications()` / `deliver_notifications()`: subscriptions, including those already open, discard events while notifications are dropped; `subscribe` still reaches the wrapped Backend.

Setting a count replaces the remaining one. An unavailable call is neither duplicated nor counted as a duplicated call, and a failed claim does not use up a dropped claim. `capabilities` is never affected.

A decorator works on every adapter unchanged, so the Redis adapter gets fault injection without code of its own, and adapters carry no test hooks in their transitions. Faults sit at the boundary where real ones happen, between a node and the Backend. Faults inside one atomic transition are not injectable, by design.

**Every-method calls.** `call_every_method(&dyn Backend)` calls each async `Backend` method once with fixed sample arguments and reports each result. It serves tests that hold for every method alike, such as an adapter failing each method it does not implement yet.

**In-memory Backend skeleton.**

- State is one `std::sync::Mutex<State>` rather than `parking_lot::Mutex`: [§20](../spec/20-backend-memory.md) allows either, and the standard mutex needs no new dependency. `State` has one part per concern (time, contracts, nodes, membership, calls, streams, expiry, notifications, crypto, audit), each in its own module, so each family of methods extends its own part.
- A transition that panics while holding the lock poisons it. Every later method fails with `BackendError::Internal` whose source is `MemoryBackendError::StatePoisoned`: the state may be half-changed, so it is never used again.
- A method not implemented yet fails with `BackendError::Internal` whose source is `MemoryBackendError::NotImplemented { method }`. `Internal` is not retryable, so no caller loops on it.
- `now` reads the injected clock and never returns less than an earlier `now`, even if the clock steps back, as a host clock can.
- Capabilities: `native_expiry: false`, `notifications: true`, `durable: false`, `multi_node: false`, as [§20](../spec/20-backend-memory.md) states, and `max_value_bytes: u64::MAX`, as the in-memory Backend has no size limit of its own. Payload sizes are bounded by the gateway's caps before data reaches the Backend.

**Runtime.** `tokio` 1.54.1 (MIT) is a dev-dependency of `ostrel-backend` and `ostrel-backend-memory` with `rt` and `macros`, to run async tests. The suite's library code depends on no runtime.

## Consequences

- Each catalogue code appears once as a function and once in `run_conformance!`; forgetting the macro entry leaves a test unrun, which review of the macro catches.
- `--all-features` workspace builds compile the suite; product builds of `ostrel` do not, because no product crate enables the feature.
- Faults that need a hook inside an adapter, such as a node dying between two steps of one transition, cannot be injected. The spec's atomic transitions make such a state unobservable, so the suite does not need them.

## Alternatives considered

- **`pub async fn run_conformance(factory)` running every test**: rejected; one failure hides the rest, and tests could not be filtered or reported per catalogue code.
- **Adapter-specific fault hooks** (a test mode inside each adapter): rejected; every adapter would reimplement the same faults, and test hooks would sit in production transitions.
- **A public, unconditional `conformance` module**: rejected; fault injection would be compiled into product builds.
