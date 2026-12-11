# Testing

Ostrel is built test-first. Decisions: [ADR 0021](adr/0021-test-driven-development.md) (the TDD protocol) and [ADR 0022](adr/0022-test-taxonomy-and-layout.md) (where tests live and how they run).

## The loop

For every change to behaviour:

1. **Write the test(s)** for the behaviour you are about to build, before the code exists.
2. **Run them and watch them fail.** A compile error because the function or type does not exist yet counts as red. A test that passes before the code exists tests nothing: fix the test.
3. **Write the code** that makes them pass, and nothing more.
4. **Run them again.** If they fail, change the code under test, never the test, and repeat until green. Changing a test is allowed only when the test itself is wrong about the specified behaviour, and must be said explicitly in the PR.
5. **Observe green**, then refactor with the tests as a safety net, re-running them after every step.

Do not commit after each step. A work package is committed in this order, so a reviewer can check out the first commit and see it fail:

1. **The failing tests**, as `test(<crate>): …`, with the red output (failing test names and why they fail, or the compile errors) in the commit body. The tests may reference types and functions that do not exist yet; no production code is in this commit beyond empty module declarations.
2. **The code** that makes them green, as `feat(<crate>): …` or `fix(<crate>): …`, plus any later refactoring commits. A test changed in these commits is called out in the PR as a test that was wrong.

Summarise the red in the PR description as well.

Every module with logic has its own sibling unit test file (`foo_test.rs`, see below) that specifies its rules and error paths directly; integration tests through the public API do not replace it. Plain data declarations with no behaviour are exempt. Reviews check the per-file line coverage (`cargo llvm-cov nextest -p <crate> --summary-only`): an uncovered line is either a missing test or dead code, and is resolved as one or the other. There is still no coverage percentage target.

TDD is mandatory for all library code. For the composition root (`main.rs` wiring), askama templates and generated code, tests are still required, but they may be written at integration level after a spike. For Backend adapters, the conformance suite is the test-first artifact: write the conformance tests for a Backend method before implementing it in any adapter.

## Test everything, not just the happy path

Each behaviour is tested for:

- the success path(s), and every distinct branch of the rule being implemented;
- **every illegal argument and violated precondition**: each gets a test asserting that it fails loudly, with the specific typed error (or documented panic) expected. Silent clamping, defaulting or ignoring is a bug unless the spec requires it (caller tightening clamps by design; config caps reject by design);
- every unsupported case the spec names (exchange pattern not supported on a listener, option on the wrong op kind, …), asserted with the exact outcome, reject reason, rule code or detail code from the spec;
- boundaries: zero, one, the limit, the limit plus one; empty strings and collections; maximum sizes; expiry exactly at `expires_at`;
- concurrency and time where they matter: parallel racing callers, notifications lost, a node dying between two steps, a clock advanced past a deadline.

Coverage is measured for information (`just coverage`) and never targeted. A suite that covers every specified rule and every way to violate it is the goal, not a percentage.

### Make illegal states unrepresentable first

Prefer types that cannot hold invalid values over checks scattered through the code. Domain identifiers and values (`OpId`, `CallId`, group names, idempotency keys, durations, sizes) are newtypes with a validating constructor (`TryFrom`/`FromStr` returning a typed error). Their tests concentrate on the constructor: every accepted shape and every rejected one. Code that receives the newtype needs no re-validation and no re-test of the same rule.

### Property-based tests

Use `proptest` where an algorithm has a law that example tests cannot cover well: descriptor canonicalisation and content hashing (equal descriptors hash equal regardless of input order and source info), GCRA rate limiting, backoff and jitter bounds, breaking-change checking (a revision is always compatible with itself; additive changes are never breaking), stream sequence and credit accounting, request hashing (equivalent JSON and protobuf requests hash equal).

## Where tests live

| Kind | Location | Scope | Runs in |
|---|---|---|---|
| Unit | `src/foo_test.rs` next to `src/foo.rs` | One module, including private items | `just test` |
| Integration | `crates/<crate>/tests/*.rs` | One crate through its public API; may start containers | `just test` |
| Conformance | harness in `ostrel-backend` (`conformance` module); invoked from each adapter's `tests/` | Backend behaviour, executable spec | `just test`, `just conformance` |
| End-to-end / acceptance / chaos | `crates/ostrel-e2e/tests/e2e/` (one test binary, one module per group) | Multiple node processes, SDKs, Redis, failures; milestone acceptance criteria. The Backend conformance criterion is `just conformance`, which `just test` runs ([ADR 0094](adr/0094-the-end-to-end-harness-node-processes-on-redis-in-one-test-binary.md), [ADR 0096](adr/0096-the-end-to-end-harness-a-manual-clock-typed-config-and-the-frames-a-scenario-writes.md)) | `just e2e` |
| Benchmarks | `crates/ostrel-bench` | Performance; never a gate | `just bench` |

### Unit test files

A unit test file sits next to the file it tests and is included as a child module, so it can test private items and is compiled only for tests. At the bottom of `src/admission.rs`:

```rust
#[cfg(test)]
#[path = "admission_test.rs"]
mod admission_test;
```

and `src/admission_test.rs` starts with `use super::*;`. For `src/admission/mod.rs`, the test file is `src/admission/mod_test.rs`. Use exactly this form everywhere; `xtask/src` is the reference example.

### Conformance tests

Every test in the conformance catalogue ([spec Appendix F](spec/f-conformance-catalogue.md)) carries its immutable code in the function name, e.g. `f28_group_max_in_flight_enforced_across_parallel_claimers`. New conformance tests get the next free code appended to the catalogue in the same change. Both adapters run the same suite, each from an integration test that invokes `ostrel_backend::run_conformance!` with its `BackendFactory`; a new catalogue test is a public `fN_…` function in the `conformance` module plus its entry in that macro. An adapter-only behaviour is not a conformance test.

### Naming

Test names state the behaviour and the condition, in glossary terms: `admit_rejects_empty_idempotency_key`, `cancel_before_claim_completes_with_executed_no`, `retry_safety_rejects_responder_lost_for_at_most_once`. No `test_1`, `works`, `happy_path`.

## How tests are written

- One behaviour per test; arrange, act, assert, readable top to bottom. Some duplicated setup is fine; shared builders and fixtures go to `ostrel-testkit` (or a `test_support` module in the crate) once three tests need them. No helper may hide the assertion that the test is about.
- Assert exact values: the specific error variant, outcome code, reject reason and detail code, not "is an error".
- Ports: a test that starts a node binds port zero and reads the ports from the `this node bound a port` lines the node logs. It never binds a port and releases it for a node to take; another test process can take it in between. A port a test needs a node not to get is held by a listener for the whole test.
- Deterministic time: inject the `Clock` port and use `ManualClock`, or tokio's paused time. Never `sleep` to wait for something; await a condition or advance the clock.
- Deterministic randomness: seed every random source used in a test.
- Prefer fakes (the in-memory Backend, a fake `KeyProvider`) to mocks. Never mock what you do not own; wrap it behind a port first.
- Containers: Redis-dependent tests start Redis or Valkey with `testcontainers`. A test that needs a container says so in its name or module, so it can be filtered; every test of `ostrel-backend-redis` may start one. A test that needs Docker fails when the daemon is unreachable; it never skips.
- A flaky test is a bug. Retries are disabled in the runner; fix the race or the test, never re-run until green. The rules that make a test deterministic by construction, the checklist to run before committing one, and what to do when one fails once, are in [`.opencode/skills/deterministic-tests/SKILL.md`](../.opencode/skills/deterministic-tests/SKILL.md); they bind every test in the repository.
- `ostrel-testkit` depends on product crates, so a crate's **unit** tests (`foo_test.rs`) must never use it: they would link a second copy of the crate under test and its types would not match. Crates allowed to dev-depend on it ([`architecture/dependency-rules.toml`](architecture/dependency-rules.toml)) use it from their `tests/` integration tests only. Domain crates test against `ostrel-backend-memory` or local fakes instead.
- The embedded node (`ostrel_testkit::node`) is behind the testkit's `node` feature, which no crate gets unless it asks for it. A crate built alone without the feature does not link the node, but the workspace gate (`--workspace --all-features`) turns it on for its one unified build, so there every test binary that uses the testkit links it; every file in the `tests/` of a crate that enables `node` is its own binary and links the whole node, so such a crate keeps its node-using integration tests in one `tests/` file.

### The end-to-end harness

A scenario starts a `Cluster` of `ostrel serve` processes on one Redis container and talks to it as a caller, a responder, an operator or a stranger. What it can ask for ([ADR 0094](adr/0094-the-end-to-end-harness-node-processes-on-redis-in-one-test-binary.md), [ADR 0096](adr/0096-the-end-to-end-harness-a-manual-clock-typed-config-and-the-frames-a-scenario-writes.md)):

- **The config as values.** `ConfigOptions` (clients and their secrets, `authz`, token lifetime, signing keys, a federated issuer, control principals, payload limits, the timeout of every op) and `Timing` (heartbeat, lease, reapers, grace periods, drain) render the config files. The defaults are the cluster every scenario has had, and options that contradict each other are refused before a node starts.
- **A clock it moves.** `ConfigOptions::manual_clock` makes the nodes and the Backend read a clock `Cluster::advance_clock` moves, so a dedup window, a backoff bound or a thirty-minute deadline is crossed without waiting. Only the suite's own node binary reads it; `ostrel serve` never does. `advance_clock` answers once every running node has read Backend time again, so the deadline of a call admitted right after it is in the new time ([ADR 0110](adr/0110-an-advance-of-the-manual-clock-reaches-every-node-before-the-harness-returns.md)) A node's own time and the time its scripts hand the Backend are the one clock, so a reaper that finds an entry due by an advance never computes an instant in the time before it ([ADR 0131](adr/0131-a-node-moves-its-own-clock-before-the-time-its-scripts-hand-the-backend.md), whose two moves of the clock the one clock of ADR 0177 replaces). The scripts of several nodes run at the latest time any of them was given, so time never goes back from one script to the next, as on Redis `TIME` ([ADR 0132](adr/0132-under-an-injected-clock-a-script-runs-at-the-latest-time-any-script-of-its-prefix-was-given.md)). The clock stands still between advances: the nodes' own time and the time their scripts hand the Backend are one clock that moves only by `advance_clock`, a node waits on it (`Clock::sleep_until`) and checks access tokens against it, so a throttle waited out at admission, a retry's avoided Session and the expiry of a token are crossed by an advance and never by waiting ([ADR 0177](adr/0177-a-cluster-on-a-manual-clock-can-stand-still-between-its-advances.md)). A stalled wait names what the nodes warned about: the message of `Stalled` appends the latest ten warn and error lines the nodes printed since the process began (the runner starts a process for each test, so these are the scenario's own), which name an entry a reaper claimed and did not handle. A rejected call writes nothing, which a scenario shows with the nodes' admitted and ended counts and the keys Redis holds for calls (`written` in the suite's support module).
- **The `test-clock` feature.** The loops a scenario orders a move of the clock on announce themselves (`Cluster::until_every_instance_asleep`, `until_exactly_instances_live`) only in a build of `ostrel-core` with the feature `test-clock`; without it a node names no loop instance and keeps no mark of an open watch. `ostrel-e2e` enables it for the nodes it launches, and Cargo unifies features over the packages of a build. The workspace's `default-members` therefore leave out `ostrel-e2e` and `ostrel-bench`, so a `cargo build` that names no package builds the `ostrel` binary with the feature off, as `-p ostrel` does; only a build that asks for them (`--workspace`, `-p ostrel-e2e`) turns it on. A bare `cargo build` or `cargo test` at the root therefore skips those two crates: the `just` recipes name them. The check that a release binary has the feature off is a deferred row.
- **Frames.** `RawClient` writes any frame of the caller, attach and responder streams in any order; `FrameRelay` sits between a client and the nodes, counts the frames of each stream by kind and swallows the next one of a kind a scenario names; `Proxy` cuts and redirects connections, swallows what crosses them, or holds it, in order, and counts the chunks it holds; `Extra::redis_relay` gives each node a `Proxy` of its own in front of Redis (`Node::redis_relay`), so that a scenario makes a Backend outage a fact it observes on every node, and `Extra::redis_command_timeout` puts the node's own wait for an answer out of reach. `Cluster::client_through` is an SDK client of a gateway that serves no tokens, such as a relay's, which takes them from a node: a relay behind a proxy counts the frames the SDK writes while the proxy cuts its connection.
- **Responders.** A responder is also written by hand, as a raw Session that registers, takes the invocations it is given and answers them or does not (`tests/e2e/session.rs`). A scenario that needs a call to stay `QUEUED` runs on a heartbeat of minutes, because a responder that spent its last credit is advertised with none after its next heartbeat. The warehouse responder is scripted by the `order_id` (or `parcel_id`) of the call, with gates a scenario releases; `--shipping` makes it serve the third example contract too, and `Cluster::responder_through` starts one behind a `FrameRelay`.
- **Operations.** `Cluster::restart_node_with_keys` replaces a node by one on another signing key set, as a rolling restart does; `Cluster::run_cli` runs the node's binary as an operator does (`ostrel contract push`); `DevNode` starts `ostrel dev`; `ClusterOptions::server` makes Valkey the cluster's server; `Redis::pause` and `unpause` stop and restart its answers without losing its data; `Extra::log_level` starts the nodes at debug level, where a call leaves log lines. `Cluster::responder_via` takes a responder's tokens from a server a scenario cuts, and `descriptors::Contract` changes a contract and computes the content hash a registration of it carries.
- **Waits** are conditions with a name and a bound (`until`, `bounded`); a tolerance is a spec quantity plus the named `GRACE`. A hosted runner is slower than a laptop, so no scenario relies on a margin. The SDK renews its tokens by the clock it is given, which a scenario moves on a responder (`ResponderProcess::advance_clock`). A scenario that runs on real time takes its lifetimes from the protocol's own worst case (the heartbeat a renewal waits for) and leaves each step a window that holds under every legal interleaving; a step that follows another that may take the whole lifetime waits for a condition, never for a time.

### Chaos tests

A chaos scenario ([ADR 0184](adr/0184-a-seed-chooses-what-chaos-hits-and-at-which-observed-point-and-never-when.md)) lets a seed choose what is hit and at which observed point of the scenario, never a time. The source is `ostrel_e2e::chaos`.

- **Add a point.** Add a variant to the scenario's points and a method that reaches it by conditions the scenario observes (a responder's `started` line, a node's `held dispatch` acknowledgement, a call's state), then hits it. Draw the point with `Chaos::at_which_of` and the victim with `Chaos::which_of`, in that order, and keep each draw's list a fixed array. Add the point to the test that asserts the committed seeds cover every point, victim and fault; if no committed seed reaches it, change `chaos::SEEDS` (the unit test of the source asserts its own two draws still cover) and say why.
- **Add a case.** A scenario runs one nextest case per committed seed, named for the seed (see `no_call_is_lost`): the macro asserts at compile time that the case's seed is the one named. A family whose points differ from `chaos::SEEDS`, or that must reach combinations of them (`LOST_CALL_SEEDS` adds the roles a victim has), keeps a list of its own (`PLAIN_SEEDS`, `LOCAL_QUOTA_SEEDS`, ...) that its coverage test names, and reads it with `chaos_support::committed_seed`; the helpers the families share (`storm`, `held_call`, `kill_node`, `until_completed`) live in `chaos_support`.
- **Drop a notification or hold a call.** A scenario that arms anything sets `Extra::interference` in its cluster options, or its nodes are told of no arm-file directory. `Interventions` (`ostrel_e2e::interference`) arms the `ChaosBackend` decorator that the harness node puts under its Backend, by the node's launch token (`Node::launch_token`, never its process id, which a restart changes): `drop_notifications(launch, "CallChanged")` or `hold(launch, "dispatch")` (any method of the Backend port can be held; an unknown one is refused), `hold_next(launch, "admit")` (only the next call, which returns the line the node says, `held admit <n>`, numbered by the arming so that a wait cannot match an earlier arming's line), and `until_acknowledged(launch, "dropped CallChanged")` is the condition that it happened. Kill the node of a held call afterwards; a held call never answers. `hold_delivery(launch)` holds the consumer of the subscription of the node's own channel, so that the notices published meanwhile pile up in its inbox and the oldest is dropped when it is full; `report_cancels(launch)` makes the subscriptions say `reached CancelAttempt <call id>` for each notice they deliver, and `report_contracts_changed(launch)` says `reached ContractsChanged <seq>` for each change of the contracts: published after other notices (the node reads one pub/sub connection in publish order) it is reached only once the hub has taken those in, which is the condition to release a hold on, and `release_delivery(launch)` ends the hold alone. A notice lost by a reconnect of the node's pub/sub connection is made with the node's Redis relay: cut its connections and hold the resubscription (`hold_from_redis_command`), then publish.
- **Leave out of reach whatever else would recover.** A scenario about the poll configures the invoke keepalive out of reach, and says that the poll interval runs on the runtime's clock. Show the scenario by a local mutation of the behaviour in its name: it must fail on every seed that hits that point.
- **Several instances of one loop: say how many.** A call stream, a Session and a retry are loop instances named by their id (`keepalive:<call id>`, `attachment-poll:<call id>`); a move of the clock reaches only the instances asleep when it lands. Where more than one instance of a label must be moved (the caller and a duplicate waiting on one call), wait with `Cluster::until_exactly_instances_asleep(node, label, n)`, which does not take fewer for all, and for the open watches of a call, which sleep on nothing, `until_exactly_instances_live(node, "call-watch:<call id>", n)`: a stream holds that mark for exactly as long as its watch of the call holds a live subscription. A watch the Backend refused or did not open in time (`CallWatch::OPEN_BOUND`, 250 ms of real time) is never marked, and one whose subscription ended drops its mark, so a party that does not get its subscription fails the wait for the marks, with the number it saw, and is never retried.
- **Never jump past a lease that must survive.** A jump of the manual clock by a lease ends the lease of every registration, the standby's included, and its responder binds it again in a new Session after a backoff no scenario orders. `Cluster::advance_clock_past_the_lease` moves the clock in two jumps of two thirds of the lease, each waited on the registrations having renewed, so that the registrations that renew survive and what nobody renews lapses; it takes a `Dead` for every killed responder whose attempt must lapse, which is made of the `Ended` that `Cluster::kill_responder` answers once a node has logged the end of that responder's own Session (read before the kill by `Cluster::session_serving`, which is an error where it cannot tell one live Session of the group from another), so that no frame of a dead Session can renew its attempt, and it reads the lease of each such attempt from the Backend between the jumps and fails if one was renewed after the kill; it fails itself if a new Session holds a registration afterwards, and `Cluster::advance_clock_renewing` refuses any jump that reaches the lease. Every jump also moves the leases of the nodes and the leases of the attempts of every responder alike: what a scenario must see survive is kept by a heartbeat that lands inside the jump, which is why the waits observe it. A scenario with a running attempt that must survive passes it to `Cluster::advance_clock_past_the_lease_keeping` as a `Surviving`, and the wait after each jump also reads the attempt's lease in the Backend until its end reaches `rebind_floor`, the clock before the jump plus the step plus the lease ttl, an end only a rebind made after the jump gives, since a heartbeat renews the registrations and then rebinds the attempt leases. A jump the reaper of a kind applies is made with `Cluster::advance_clock_once_reapers_sleep`, once the reaper of every node sleeps. The node checks access tokens against its own clock, so a manual clock that moves by more than the token lifetime in all, whichever the lease, would expire the tokens of the caller and of every responder, which then reconnect in a Session no scenario orders: a cluster on a manual clock therefore has tokens of `TOKENS_OUT_OF_REACH_OF_THE_CLOCK` unless the scenario is about tokens and names `token_ttl` itself. A scenario never kills a responder with `ResponderProcess::kill` and then moves the clock: it kills through `Cluster::kill_responder`. The one raw kill of a responder that is left (`dead_group_member`) moves no clock afterwards.
- **A client whose node was killed is not used for a new call.** The `Proxy` in front of a killed node closes the caller's connection only when its pump to the node sees the end of the stream, which no scenario can observe, so a client keeps a connection that is being torn down for a moment after the node is gone and the proxy is re-pointed. A call started in that moment is handed to the dying connection and dropped unwritten, and an unkeyed call is never submitted again (`UNAVAILABLE`, `executed` unknown), whatever the scenario expected. A scenario that kills, drains or restarts the node its client is connected to and then makes a new call connects a new client after the re-point, as the same registered client (the idempotency scope comes from the client's identity, not its connection); `kill_victim` and `kill_admitting_node` do it for the chaos scenarios. A call already in flight on the old client is read through its own handle, which re-attaches by itself. A call started in that moment is a product question in `docs/DEFERRED.md`, not a scenario to write.
- **Replay a seed.** `OSTREL_CHAOS_SEED=<seed> cargo nextest run -p ostrel-e2e -E 'test(/no_call_is_lost::seed_1$/)'`: the failure message names the seed and prints the schedule (`seed 6: at point = ...; victim = ...`). The variable replaces the seed of every case that runs.

- **A kept failure: `chaos::no_second_execution::seed_6`.** It failed once with "the token endpoint cannot be reached" while a client was set up, on a machine so starved that every test took more than sixty seconds. The SDK bounds its token request at ten seconds, a product constant equal to `GRACE`, so that bound is a failure bound of the scenario: a starved machine reaches it. What was established: the failure is at client setup and the bound is the SDK's. What was not: whether the request timed out or the connection was reset, because the error does not tell the two apart. The scenario is not rerun to green; it is open until the SDK reports which of the two it was.

## Commands

All through `just` (the same recipes run in CI):

| Command | What it runs |
|---|---|
| `just test` | All unit, integration, conformance and doc tests except `ostrel-e2e` |
| `just test-crate <crate>` | The tests of one crate |
| `just conformance` | Only the Backend conformance tests |
| `just e2e` | End-to-end and acceptance tests (needs Docker); arguments go to nextest, so `just e2e --partition count:1/3` runs the first third. CI runs the three thirds as the jobs `e2e (1)` to `e2e (3)`, each at two test threads ([ADR 0189](adr/0189-the-end-to-end-job-runs-in-three-shards-of-nextests-count-partition.md)), and the demos in the first |
| `just coverage` | Coverage report (informational) |
| `just bench` | Benchmarks |
| `just ready` | The full done-gate: format, lints, architecture check, tests, docs, dependency policy |

`just test`, `just conformance` and `just ready` start Redis and Valkey containers, so they need a reachable Docker daemon, as `just e2e` does. When the recipes themselves run in a container, mount the daemon's socket into it; testcontainers then reaches the servers it starts through the Docker bridge gateway:

```sh
docker run --rm -v /var/run/docker.sock:/var/run/docker.sock -v "$PWD":/work -w /work <dev-image> just ready
```

While iterating, narrow to one test with nextest's filter: `cargo nextest run -p ostrel-core admission_` (and check that more than zero tests ran).
