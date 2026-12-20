# M9 review: TypeScript SDK and tooling (`sdks/ts/**`, ADRs 1000–1019)

Tip reviewed: `251843db7` (worktree `ostrel-wt/m9`). Read-only. Nothing was run except `npm ls --omit=dev --all --parseable` (read-only) and reads of the installed vitest 5.1.2 source to confirm matcher semantics. Paths are relative to the repo root.

## MUST

### [MUST] The conformance package's unit tests never run, and CI plays no TS scenario, so the TS driver and its scripted Responder are checked by no gate
- `sdks/ts/vitest.config.ts:7`: `include: ['packages/*/src/**/*.test.ts']`. This excludes `sdks/ts/conformance/src/*.test.ts` (`clock.test.ts`, `contract.test.ts`, `trace.test.ts`, 20 tests).
- `sdks/ts/conformance/vitest.config.ts` exists, but nothing invokes it. `grep` for `conformance/vitest` over `justfile`, `.github/workflows/*.yml`, `package.json` and `checks/run.mjs` finds nothing. `ready` (`sdks/ts/package.json:20`) runs `coverage` with the root config only. `checks/run.mjs:15` runs only `checks/vitest.config.ts`.
- Coverage `include: ['packages/*/src/**/*.ts']` (`sdks/ts/vitest.config.ts:12`) leaves `conformance/src` (driver.ts 729 lines, responder.ts 389, clock.ts 146) outside every threshold.
- `.github/workflows/ci.yml:57-58` `sdk-conformance` has `matrix: lang: [rust]`. The comment at :49 says "a port adds its language here when its driver exists". The TS driver exists, and `just sdk-conformance ts` exists (`justfile:72-74`), but CI does not run it.
- Result: `DriverClock` (the clock that every timer scenario reads), the dispatch in `driver.ts` and `responder.ts` (no unit test, per the orchestrator's own `.brief/notes-sweeps.md:43`) have no automated check on this branch. A change that breaks `DriverClock.asleep` (for example, dropping the `asleep === 0 &&` guard in `clock.ts:98`), or that turns `advance` into a no-op, passes `just ready-ts` and CI.
- What I would do: add the conformance config to `ready` (for example `vitest run --project` or a second `vitest run --config conformance/vitest.config.ts` inside `coverage`) and bring `conformance/src` under the coverage include or a stated threshold. Add `ts` to the `sdk-conformance` matrix with Node set up, or state in the PR that TS conformance is unplayed in CI.

### [MUST] Ports are still chosen by bind-0-close-reuse in two places
The production `freePorts` was removed (`87df26ba9`), but the pattern survives in tests:
- `sdks/ts/packages/sdk/src/wire/connection.test.ts:60-72` (`unusedPort`): it listens on 0, reads the port, closes, and then `:75-85` dials it and asserts `ECONNREFUSED` and the exact `ConnectFailed` message. Vitest runs files in parallel workers, and every other test binds `listen(0)`. If the OS hands the closed port to another worker's server in between, the dial connects and the test fails, or hangs to `GRACE_MS`. That is exactly the shape the deterministic-tests skill forbids.
- `sdks/ts/packages/testkit/src/testing/fake-node.ts:37-42` (`closedPort`): it gets a port the same way and reports it as the control port for the `silent` and `dies` modes (`node.test.ts:132-152`). The outcome is fairly robust, because a stranger would have to answer 200 on `/api/v1/contracts`. It is still the forbidden pattern, and the "removed structurally" claim is false for `sdks/ts` as a whole.
- What I would do: for `ConnectFailed`, inject the dial failure through the existing `Dialer` seam (`testing/gateway-rig.ts` already fakes dials), or hold a listening server that destroys each socket and assert the handshake-failure path instead. For the fake node, have it report a port it keeps bound with a server that never answers (silent), or drop the port line and only exit (dies).

### [MUST] ADR 1019 and ADR 1001 state things the code no longer does, or never did
- `docs/adr/1019-…md:12`: "A `trace` argument is accepted and the command runs without it: the runtime has no trace propagation". This is false. `conformance/src/driver.ts:207-219` runs every command `inTrace(named, …)`, and `conformance/src/trace.ts` exists with tests. The title, :12 and :27 also say that unbuilt commands (streams, broadcasts, Responder) answer `unknown_command`. All of them are now dispatched (`driver.ts:265-302`). The ADR is `Accepted` and its "What would change this" has happened, but it was neither amended nor superseded. This breaks the "keep docs true" rule.
- `docs/adr/1001-…md:12`: "Wall time is read once at the start and advanced by the monotonic reading, so a call deadline never moves with the system clock." `RuntimeSource.wallMs()` returns `Date.now()` on every read (`packages/sdk/src/time.ts:120-122`). `handle.ts:292,297` computes the re-attach time left from `gateway.wallMs()`, so a call deadline does move with the system clock. Only `token.ts:133` anchors wall-at-start. The behaviour matches Rust (`crates/ostrel-sdk/src/time.rs:307` `SystemTime::now()`) and the deadline is a wall timestamp from the node, so the code is defensible. The ADR sentence is false and should be corrected.

## SHOULD

### [SHOULD] `DriverClock` has the same "phantom" semantics 9d found; the TS driver runs each line concurrently; TS escapes the two known instances only through event-loop structure
- `conformance/src/clock.ts:43-77`: a dropped timer (signal aborted) is removed from `#asleep` and counted in `#began`/`#beganSinceAdvance`, and is never decremented. `clock.test.ts:82-95` pins this ("counts it began and never ended"). So the second clause of `asleep` (`clock.ts:96-99`, `asleep === 0 && beganSinceAdvance >= count`) can be answered by a timer that was armed and cancelled.
- There is an extra phantom source that Rust lacks. `clock.ts:45-50` counts `began` for a signal that is already aborted, before any sleep. Rust counts `began` on first poll (`manual_clock.rs:221-224`), and a future dropped unpolled never counts.
- Every timer the SDK bounds through `Time.timeout` drops its sleeper when the work wins (`packages/sdk/src/time.ts:89-108`). For example, `CallStream.next()` (`wire/call-stream.ts:79`) drops an `sdk-keepalive-silence` timer on every frame.
- `conformance/src/main.ts:43-60`: each line is dispatched with `driver.run(...)`, not awaited, and the next line is read at once. This is the shape 9d fixed in Java with `FirstWait`. Node's `readline` emits all lines of one stdin chunk synchronously, so an `asleep` following `result` in the same chunk is evaluated before `result`'s first microtask, and can be answered by the phantom of the `Accepted` read.
- My reading of why TS still passes `three_missed_keepalives…` and `a_stream_that_is_silent…` (not measured): the TS SDK re-arms the silence timer in the microtask chain of the same macrotask (the stdin `line` event or the HTTP/2 data event) that dropped or caused it. So the timer is armed before the runner's next command (`advance`) can arrive. That ordering comes from the event loop, not from the clock or the driver. Any `await` on I/O before arming (a token renewal, a connection slot) reopens the race. The 125/125 TS conformance result is not evidence of absence.
- What I would do: apply the root fix proposed in `m9d/.brief/harness-finding-asleep-race.md` (a dropped sleeper decrements `beganSinceAdvance`) in `DriverClock` and in Rust together. Count `began` for an already-aborted signal only if Rust does. Add a `clock.test.ts` case where a dropped timer must not satisfy `asleep`.

### [SHOULD] Driver arguments `ms` and `count` accept negative and fractional values; the clock can run backwards
- `conformance/src/driver.ts:68-74` (`number`) accepts any finite number. `advance` with `ms: -5` moves `#now` back (`clock.ts:81`), and `count: 0` answers at once. Rust parses `u64` (`rust_driver.rs` `milliseconds()`), so a typo in a scenario fails under Rust and silently passes or misorders under TS.
- `ms: 0` is handled correctly (`clock.ts:80-92`: it clears `#beganSinceAdvance`, wakes nothing, and `#until` resolves at once). However, no test covers it, and the narrow fix for the phantom race relies on it.
- What I would do: refuse non-integer or negative `ms`/`count` as `argument`, and add a test each for `advance(0)` clearing the since-advance count and for a negative value being refused.

### [SHOULD] "The generated wire messages come from the gateway proto as it is now" checks only a hash file the generator writes beside them
- `packages/sdk/src/wire/generated.test.ts:11-17` compares the proto's SHA-256 with `gen/PROTO_SHA256`. A hand-edited `gateway_pb.ts`, a `protoc-gen-es` bump without regeneration, or a `PROTO_SHA256` updated without regenerating all pass. `scripts/generate-wire.sh --check` (:9,17-19) does the real diff, but `ready`, `justfile` and CI never run it (grep finds no call).
- What I would do: run `generate-wire.sh --check` in `ready-ts`/CI (protoc is pinned for Python already, `ci.yml:21`), or rename the test to say what it checks.

### [SHOULD] Two homes for the op-id rule
- `packages/sdk/src/ids.ts:63-103` (`readOpId`/`isOpId`) and `packages/sdk/src/responder/op-id.ts:39-75` (`parseOpId`) reimplement the same parse with the same messages, each with its own `PROTOBUF_IDENTIFIER` and major-version regex. This breaks rule 4 ("every rule or mapping has one home"). Both currently match `OpId::from_str` (`crates/ostrel-gateway-proto/src/identifiers/op_id.rs:118-150`), but nothing keeps them equal.
- What I would do: keep one, either `parseOpId` throwing `OpIdError`, or `readOpId` with the other derived from it.

### [SHOULD] The test kit's `responder()` says the runtime has no Responder; it has one
- `packages/testkit/src/node.ts:250-254`: `TestkitSeamError('a responder is not wired into this test kit: the runtime has none yet')`, which `node.test.ts:163-168` pins. `packages/sdk/src/index.ts:80-82` exports `Serve`, `Ready` and `ServeError`. The message is false and reaches users.
- What I would do: wire it, or change the message to say the kit does not wire one yet.

### [SHOULD] ESLint ignores `checks/**` entirely
- `sdks/ts/eslint.config.js:6`: `checks/**` is in `ignores`, so `checks/golden.test.ts`, `checks/surface_check.ts` and the `.mjs` scripts get no lint, including `no-floating-promises`. They are type-checked by `checks/run.mjs`, but not linted. If the exclusion is for the `@ts-expect-error` usage file, narrow it to that file.

## NOTE

- **`toMatchObject` (26 occurrences: 22 in `packages/sdk`, 1 in `conformance/src/trace.test.ts:20`, 3 in `checks/golden.test.ts`).** I read every one. Each is either paired with exact assertions on the load-bearing fields of the same object, or matches the whole meaningful shape:
  - Headers: `ostrel-capabilities` with `toBe`, payload with `toBeUndefined` or `fromBinary`, and `timeout` with `toEqual` alongside.
  - `client.test.ts:375-386`: key, request id, time left and session count.
  - `ops.test.ts:79`: arrays inside `toMatchObject` must match in length.
  
  None hides what matters. The weakest is `client.test.ts:362/366` (`idempotencyKey` only), and `:375-386` covers it.
- **`expect` in loops that may not iterate:** `ostrel.broadcast.test.ts:130-133`, `ostrel.channel.test.ts:161-164` and `ostrel.request-stream.test.ts:260-263` use `for await … { expect; break }`. If the iterator yields nothing, the inner `expect` never runs. Each is followed by an exact assertion that would then fail (`collected` toEqual with the branch, `rstCode: 8`), so none is vacuous. There is no `expect.assertions`/`hasAssertions` anywhere. I found no `expect` inside a handler or callback that can silently not run.
- **Error matchers are strong.** Vitest 5.1.2 `isErrorEqual` (`node_modules/vitest/dist/chunks/index.D5jWOaqm.js:1030-1042`) compares `name`, `message`, `cause` and all own enumerable fields. So `toEqual(ServeError.refused(code, msg))` (for example `responder/serve.test.ts:117,405`) does check `code` and `nodeMessage`, and `toThrow(new NodeStartError(...))` checks the class `name`.
- **Negative read synchronously:** `responder/attempts.test.ts:447-451` reads `started(handlerDeadline) === 0` straight after `attempts.start`. This holds only because `#run` → `#untilDeadline` arms synchronously (`responder/attempts.ts:153-199`). A change that arms after an `await` for a missing `timeLeftMs` would not be caught. Read it after `await attempts.finishedWake.wait()` or after a turn.
- **Unseeded randomness:** `backoff.test.ts:54-57` ("is drawn uniformly") uses `Math.random` through `ReconnectBackoff.uniform()` and checks only `> 20` distinct values out of 200. It practically never fails, but it does not prove uniformity, and it is nondeterministic by construction.
- **ADR 1014, response path:** `responder/attempts.test.ts:319-326` asserts the resent bytes equal `bytes(5)`. The handler returns raw bytes, so a re-encode of a typed response on resend would go unnoticed (protobuf-es encodes deterministically). Only the structure (`Handled` carries bytes) protects it. The declared-error path is pinned properly (`:813-829`, a non-deterministic encoder counted once). The counter `encoded` is shared at `describe` level (`:796`) but used by one test.
- **Testkit:**
  - It discovers ports from `{"msg":"this node bound a port",...}` on stdout (`launch.ts:57-62`). This matches `crates/ostrel/src/node/start.rs:158-166` and the default `--log-format json` to stdout (`cli.rs:18`, `telemetry.rs:28`).
  - Every test uses the fake (`testing/fake-node.ts`), which shares that assumption. No test or CI job runs the TS kit against a real `ostrel` binary or image; Python has `example-tests-python`, TS has no equivalent.
  - After it is ready, stdout lines (`node.ts:129`) and stderr (`node.ts:148`) keep accumulating for the node's lifetime.
  - The image path passes a never-settling `ended` (`node.ts:189`), so a container that exits waits the full `readyWithinMs`.
  - `stop()` is `SIGKILL` only (`node.ts:161`).
  - The readiness poll uses `Date.now()` with a 25 ms pause (`node.ts:85-104`). It is a failure bound in product code, which is fine.
- **Timers in tests:** `bounded` (`testing/bounded.ts`, `GRACE_MS` 10 s), `until` (`testing/until.ts`, `setImmediate` polling) and `session.test.ts:91-95` are failure bounds. `testTimeout = GRACE_MS + 5000` (`vitest.config.ts:10`) outlives them. `time.test.ts:172` (wall within 5 s of `Date.now`) and `:175` (a real 1 ms sleep) exercise `RUNTIME_TIME` itself, which is fine. I found no fake timers mixed with I/O.
- **Gate shape verified:**
  - `ready` runs `format:check → build → lint → coverage (precoverage builds again) → check:golden → licenses` (`package.json:20`), so build→lint→test holds.
  - Coverage is `perFile`, lines/statements/functions 100, branches 90, over both `packages/sdk` and `packages/testkit`. Exclusions are `*.test.ts`, `**/testing/**` (test doubles only; I checked that no runtime code lives there) and `wire/gen/**`.
  - There are no `v8 ignore`/`istanbul ignore`/`c8 ignore`, no `.only`/`.skip`/`.todo`/`it.fails`/`skipIf`, and no `retry`/`repeats`. `passWithNoTests: false` is set in all three configs.
- **gRPC framing in the fake:** `testing/scripted-peer.ts:4` frames with the SDK's own `encodeMessage`/`MessageReader`, but `wire/grpc.test.ts:24-30` pins those against literal bytes (`[0,0,0,0,3,7,8,9]`), so the shared assumption is anchored. The token endpoint is faked by a real `node:http` server (`token-source.test.ts:34`).
- **Licence check:** `npm ls --omit=dev` lists `@bufbuild/protobuf` and `@opentelemetry/api` as what ships. The script walks the workspace packages correctly.
- **Wall clock in a request id:** `call.ts:45` uses `Date.now()` for the uuidV7 request id, outside the `Time` seam. Rust does the same for ids. This is only worth stating.
- **Glossary:** "server" appears only as the Node `http`/`http2`/`net` server in test helpers, which is acceptable. I found no provider, worker, callee, broker, store or scatter in identifiers, comments or messages of `sdks/ts` (I grepped the non-generated sources).

## Could not check
- I did not run the TS conformance scenarios (that needs cargo and the runner), so the phantom-race exposure is reasoned from code, not measured.
- I did not run vitest or coverage on a copy, so I have not confirmed that per-file coverage meets 100/90 at this tip.
- I did not read `streaming.ts` (490), `wire/gateway.ts` (669), `responder/serve.ts`, `responder/session.ts`, `broadcast.ts` or `conformance/src/responder.ts` in full. Because of that, parity of executed NO/UNKNOWN rules, frame-kind violations, cancel decoding and wire sorting (ADR 1015) against `crates/ostrel-sdk/src` is not verified beyond op-id parsing (matches) and `ServeError.nodeMessage` (unit-tested and asserted through `toEqual` at the session level).

**Read in full:** `conformance/src/clock.ts`, `clock.test.ts`, `main.ts`; `packages/testkit/src/{node,launch,control,node-source}.ts`, `node.test.ts` (1-200), `testing/fake-node.ts` (1-90); `packages/sdk/src/time.ts` (40-151), `testing/{manual-time,until,bounded}.ts`, `responder/{op-id,serve-error,serve-error.test}.ts`, `ids.ts` (20-105), `wire/generated.test.ts`; `vitest.config.ts` ×3, `eslint.config.js`, `package.json` ×3, `scripts/*`, `checks/run.mjs`; ADRs 1001, 1014, 1019; `crates/ostrel-sdk-conformance/src/manual_clock.rs`; the relevant `justfile` and `ci.yml` sections.

**Skimmed or grepped:** `conformance/src/driver.ts` (1-360, 590-600), `wire/call-stream.ts` (40-130), `responder/attempts.ts` (114-205), `attempts.test.ts` (292-360, 438-452, 795-829), `handle.ts` (280-310), `wire/connection.test.ts` (55-90), `wire/grpc.test.ts` (1-80), every `toMatchObject` with its context, and every `expect` indented inside a nested block.
