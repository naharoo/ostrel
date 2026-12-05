# Deferred work

What was left out of a milestone on purpose, and what a later milestone or a later change has to pick up. It lives here, outside `docs/milestones/`, because that directory is deleted when the roadmap is done and these items outlive it.

**A change that defers something adds a row in the same change**, the way a change that adds a term updates the glossary. A row says what is missing, why it waits, who should take it, and what waiting costs. The change that does the work deletes the row.

A row sits under a milestone only where [§31](spec/31-milestones.md) puts the feature in that milestone. Anything else sits under **Not in any milestone**, or under the heading for what kind of work it is, and needs an owner before the milestone it belongs to is decomposed.

## Settle before the first release

Cheap now and breaking afterwards, because each changes a public type that users implement or depend on.

| Item | What is missing, and why it waits | Cost of waiting |
|---|---|---|
| A declared error's `retryable` flag and message | [§30.7](spec/30-sdks-codegen.md) says `.retryable()` marks an error retryable, and the wire `AppError` carries `retryable` and `message`. The generated error union is a plain enum of the op's declared messages, so a declared error is sent non-retryable with no message. M1 has no retries, so nothing observable is lost. To be taken with retries in M2. [ADR 0084](adr/0084-rust-sdk-responder-runtime-and-handler-trait.md). | Adding either changes the handler trait's return type and breaks every implementor. |
| An integer key field of `0` | [§14.2](spec/14-idempotency-dedup.md) says a non-`optional` integer key field accepts any value, including `0`. The generated stub refuses `0` as empty, so it refuses a call the gateway would admit. The test `an_integer_key_field_is_empty_when_it_is_zero` in `ostrel-codegen` pins the stub's behaviour. To be settled with the dedup rules in M2. | A caller whose key is legitimately `0` is refused locally. |
| Span ids | The call record holds only the caller's trace context and the attempt record has no span id, so the node cannot emit the spans of [§28.1](spec/28-observability.md) with ids allocated in advance. Either store a span id on the call and on each attempt, which changes the Backend port, both adapters and the conformance suite, or derive both from `call_id` and the attempt number, which departs from the spec's wording. [ADR 0085](adr/0085-observability-in-m1-what-is-measured-what-is-logged-and-what-waits.md) gives both options and their costs. §31 lists spans in no milestone; until they exist, logs carry no `span_id` and no span is emitted or exported. | Records written before the decision lack ids. |

## M2: reliability semantics

| Item | What is missing, and why it waits | Cost of waiting |
|---|---|---|
| Progress requirements | An op that sets `progress_interval` is refused by name, because no node of M1 reaps the `Progress` expiry, the interval never reaches the responder, and the node lists no `progress` capability, so `ctx.progress` is validated and coalesced but never sent. [§18.7](spec/18-responders.md), [ADR 0079](adr/0079-grpc-edge-for-responders.md). | None while the refusal stands. |
| The rest of `Invocation` | The Backend port's `Invocation` carries 11 of the proto's 22 fields ([ADR 0079](adr/0079-grpc-edge-for-responders.md)). A responder gets no `attempt_deadline` or `progress_interval`, and no `declared_errors`, which §30.7's handler context would want. | A handler cannot see its attempt's deadline from the node. |
| Owning client of a registration | A resume naming another instance's `reg_id` is not refused, because a registration records no owner. Named in §31's M2 scope. [ADR 0075](adr/0075-core-responder-sessions-and-completion.md). | Another client's registration can be re-bound. |
| `AdmittedCall.attached` | Hard-coded `false` until dedup can attach a duplicate to an original. | None until dedup exists. |
| A key on `Call` | `Call` has no `idempotency_key` setter, so the key path of [§30.6](spec/30-sdks-codegen.md) for `AT_LEAST_ONCE` cannot be generated. | Blocks the generated side of dedup. |
| What a transition made | The Backend port does not say what a transition did, so metrics read the call back after each one. A replayed result is counted again, a node that dies between the transition and the read counts nothing, rejected calls get no `REJECTED` series, and admission duration covers admitted calls only. The test `known_limitation_a_replayed_result_is_counted_again_because_the_port_does_not_say_it_was_a_replay` pins the over-count; [ADR 0085](adr/0085-observability-in-m1-what-is-measured-what-is-logged-and-what-waits.md). | Counters over-count once redelivery makes replays common. |
| A cancel answers the parties waiting only when they next read | The parties of a running call learn of the decided `CANCELLED` by reading the call every `housekeeping.poll_interval`, and a late `OK` completes the call at once. A handler that returns `OK` within one poll interval of the cancel, which the next heartbeat ack can bring about, is delivered to a party that had not read yet: the spec's "answered immediately" and its "a winning `OK` is final" meet there. The end-to-end suite stress-run under CPU load saw it in 3 of 20 runs of a handler that returned on cancel. A push from the node that accepted the cancel to the streams it holds, or a notification, would close it. | A caller whose cancel was accepted can still get the handler's `OK`. |
| Cancel reaching a responder promptly | The fast-path `CancelInvocation` and a node's own `CancelAttempt` subscription need a Backend event stream that no port delivers to a listener, and the node never sends the frame. A responder learns of a cancel from the next `HeartbeatAck`. | Cancel latency is bounded by the heartbeat interval. |
| Returning a cancellation from a handler | `ctx.cancelled_error()` is not one of an op's declared errors, so a handler cannot return it and `Result{cancelled}` is never sent. | A cancelled handler reports its own error type instead. |
| A drain that answers | `Drain` has no answer frame, so an invocation claimed while the node reads it can reach a responder that has already closed. It ends through its lease as `RESPONDER_LOST`. | A redeploy can cost one lease TTL for the attempts caught in it. |

## M3: streaming

| Item | What is missing, and why it waits |
|---|---|
| Streaming calls on a draining node | Step 4 of the drain in [§6.5](spec/06-deployment-runtime.md) ends them with `STREAM_INTERRUPTED` after `node.stream_drain_grace`, which nothing reads until streams exist. |

## M4: external edge and users

| Item | What is missing, and why it waits |
|---|---|
| The public HTTP+SSE listener | `ostrel-edge-http` is an empty crate, so port 7710 serves nothing and the SSE half of the drain of [§6.5](spec/06-deployment-runtime.md) has nothing to act on. A listener of kind `http` is refused at startup rather than half served. |
| Listener TLS | Refused at startup rather than half served. |
| User tokens | The data plane rejects every user token, so `ostrel dev` cannot accept unverified user claims as [§5.2](spec/05-binary-subcommands.md) describes. [ADR 0086](adr/0086-ostrel-dev-a-deliberate-hole-that-config-cannot-open.md). |
| User attributes in logs and spans | No call carries any attribute until user auth exists. |
| Tenant on an invocation | Tenancy is M4. |

## M5: control plane and security

| Item | What is missing, and why it waits |
|---|---|
| `ostrel ctl` | [§29.4](spec/29-control-plane.md), whole. It is a usage error today. |
| The UI | Nothing to enable without a login in `ostrel dev`. |
| Auditing a malformed `Authorization` header on the control port | Only a token that verified and was rejected is audited. The audit log is M5. |
| The rest of the metrics of [§28.3](spec/28-observability.md) | The sampled gauges (`calls_in_flight`, `queue_depth`, `registrations`, `responder_free_credits`) and the edge counters (`connections`, `sessions`, `auth_failures`). The metrics for features that arrive later (`redeliveries`, `retries`, `stream_items`, `dedup`, `throttled`, `kms`) come with those features. |

## M1 end-to-end scenarios not yet written

The acceptance criteria, the drain and chaos scenarios and the caller-visible call scenarios of `ostrel-e2e` are written. These are not, in the order of what they guard. A row says what the scenario shows and what the harness lacks for it, if anything: the harness has a relay in front of the nodes that can cut or swallow a connection, a Redis it can pause, and an issuer of control tokens.

| Scenario | What is missing |
|---|---|
| A declared application error reaches the caller with its type and payload, an error the op does not declare ends `RESPONDER_FAILED`, a reply that does not decode ends `RESPONDER_FAILED`, a panicking handler's text crosses no wire | No op the example contracts let a node serve declares an error: each op that does sets an idempotency key, which a node of this release refuses at registration. Needs a contract of its own in the testkit and, for the last two, a responder that writes raw frames. |
| Calls choose a group: two groups share an op, a call names its target group, a call to a targeted op names none | A contract with a targeted op that sets no idempotency key, and two responder processes. |
| Payloads of the largest size and of no bytes round-trip; one byte over the limit is `PAYLOAD_TOO_LARGE` | None. |
| Admission rejects before it writes anything: no token, an unknown or unexposed op, an undecodable request, a denied `authz.call`, a policy a config made invalid, a metadata key that is not allowed; a caller's timeout is clamped or refused | A cluster whose config a scenario sets: `Extra` carries it, but a scenario that wants a second client or another `authz` has to write the YAML. |
| Dispatch outcomes: zero credits end `OVERLOADED` after the claim grace, credits that free up in time are claimed, an expired registration stops being selected | None. |
| A late result wins or loses against the deadline in both orders, an attachment's own deadline ends only that attachment, a thirty-minute call survives node time | The last needs the Redis adapter's `test-clock` behind a node binary the tests run; no entry point honours it. |
| A cancel is idempotent on a terminal call, a foreign cancel is answered as an unknown call, `authz.cancel` applies, a reason travels to the responder and the call record, a cancel in the stream equals the standalone one, a cancel in the admission window | A second client in the config for the foreign cancel; a gate in the admission window for the last. |
| Attach is authorised by client or scope, a result past its retention ends `RESULT_EXPIRED`, a swept record is `NOT_FOUND`, a cut connection re-attaches once, a break before `Accepted` never sends a second `CallHeader`, `GetCall` reads a queued, a running and a finished call | A second client; a relay that counts the frames of a stream for the one-header assertion. |
| A registration refused by `authz.serve` or the caps or an incompatible contract ends `run` naming it, credits bound concurrency, a session renews its token and ends on a second `UNAUTHENTICATED`, a drain longer than the drain timeout ends `RESPONDER_FAILED`, a result lost with its acknowledgement is redelivered, a result after the reaper took the attempt is refused, a responder that registers right after a push is not refused | Short-lived tokens in the config; a relay that swallows exactly one acknowledgement. |
| A node dies between admission and dispatch, a node dies with a queued invocation, two reapers race for one transition, nodes restart one at a time under a steady stream of calls | A hook between admission and dispatch for the first; a load generator for the last. |
| A long drain keeps the draining node's lease so no node reaps its attempts, `SIGINT` drains as `SIGTERM` | A responder whose session stays on the draining node while the drain outlasts a lease. |
| Redis stopped or paused: admission ends `UNAVAILABLE` or `INTERNAL` with a call id that `Attach` resolves, readiness follows the outage, a short outage mid-call leaves the call unharmed, a long one ends it `RESPONDER_LOST`, Valkey serves the first criterion | Stopping the container; `Redis` pauses and unpauses it. |
| The token endpoint, its errors and its rate limit, federation, key rotation across a rolling restart, a config that denies `serve` after the fact, an expired token | A second signing key and a federated issuer in the config. |
| The control port: ownership, `force` by role, an identical push is a no-op, auth and roles, a removal blocked while a registration exists, `ostrel contract push` through the real CLI, a call keeps the revision it was admitted under | A second control principal of another role from the issuer, which signs any subject. |
| Observability: a trace id crosses to the handler and the logs, counters tell a known workload exactly, no secret or payload reaches any node's log, call-context fields are on every line of a call | None. |
| `ostrel dev` runs tokenless and beside another, and `serve` refuses what it allows | None. |
| Protocol robustness: a first frame that is not a header, a second header, a duplicate `reg_ref`, a half-open caller or session link | A raw gRPC client in the harness; the relay already swallows. |

## Not in any milestone

| Item | What is missing |
|---|---|
| OTLP export and exemplars | A node configured with either logs a warning that this release does nothing with it. |
| `log_payloads` | DEBUG payload logging of [§28.2](spec/28-observability.md). |
| Warming the JWKS caches at startup | Step 7 of [§6.4](spec/06-deployment-runtime.md) is met by a lazy fetch with background retry, but no node warms its caches. `ostrel-auth` has no prefetch. |
| A push does not sync the pushing node | `ContractPipeline::push` syncs the node's latest revisions before it writes and not after, so the node that took a push learns of its revision from the `contracts` notification or the next poll, and a responder that registers in that window is refused `NOT_FOUND`. The testkit's `Node::push` closes it for tests by following the push with a `check`, which syncs. The fix is a sync after a written revision in `ostrel-registry`, after which that follow-up goes. Waiting costs: a script that pushes and serves in one breath can fail now and then. |
| A responder cannot be waited for | `Serve` gives no signal that its registrations were accepted (a `ready` future or a callback on `Serve`, or a handle from `run_until`, would carry it), and an op's `wait_for_responder` above zero is refused at registration ("waiting for responders is not supported yet"), so a call made right after `Responder::start` can find none and end `NO_RESPONDERS`. The testkit steps its manual clock instead, which puts the call a dispatch grace after registration, but a test cannot know the responder is registered. Waiting costs: a test of a responder is ordered by time, not by a fact. |
| `deploy/examples/` manifests | The spec marks the location `[SD]`. Nothing yet needs them. |
| A typed answer of a contract push | `Node::push` of `ostrel-testkit` answers the human line `through_control` of `ostrel` returns, and its tests assert that wording. `ostrel` exposes the parsed content hash and diff summary nowhere public, so the typed answer needs `through_control` to return them (and the CLI to print from them). |

## Rules that sit in the wrong crate

Each is behaviour that works today, in a crate that should not own it. Moving one changes no behaviour, so each is a small work package or a rider on a milestone that already touches the target crate.

| Rule | Where it is | Where it belongs |
|---|---|---|
| A client-auth listener needs an `auth.client` section | A startup abort in `ostrel` | `ostrel-config`'s validation, so `config check` catches it in CI instead of at rollout |
| Which layout version a node may start on, and the message "run ostrel migrate" | `ostrel-backend-redis`, applied to every Backend by the binary | `ostrel-backend`, the port |
| Turning an access token into a session token | Re-sequenced in `ostrel`, beside the same two mappings that identify a caller | `ostrel-core`, in the responders |
| The `payload` key document of `keygen`: its shape, key length, encoding and naming | `ostrel` | `ostrel-crypto`, which is empty |
| Reading the `(ostrel.op)` option, and deprecated-on-the-rpc-or-its-service | Written twice: private to `ostrel-registry`, and again in `ostrel-codegen` | `ostrel-proto` |
| An infallible constructor for an op id or content hash a generator validated | None exists, so a generated client's `new` returns a `Result` where [§30.5](spec/30-sdks-codegen.md) shows none | `ostrel-proto` |
| The detail codes `INVALID_RESPONSE` and `UNDECLARED_ERROR` | Spelled in `ostrel-core` and in `ostrel-sdk`, because a client crate cannot depend on a domain crate | `ostrel-proto` |
| Which transition results count as the end of an attempt or a call, and the list of field names redacted from logs | `ostrel` | `ostrel-core` |

## Gaps in the spec, the config or the SDK

| Item | What is unsettled |
|---|---|
| `Heartbeat.regs.free_credits` | Defined in [§23.2](spec/23-edge-grpc.md) and given no meaning in [§18](spec/18-responders.md). The node does not apply it. |
| A `Moved` before `Accepted` | [§17.4](spec/17-cancellation-detach-attach.md) and [§6.5](spec/06-deployment-runtime.md) disagree. The SDK treats it as a break before acceptance and never resubmits. |
| The keepalive interval | It is node configuration a caller cannot read, so the SDK uses the default as a constant. `Accepted` could carry it. |
| `expires_in` | RFC 6749 makes it optional and [§30.3](spec/30-sdks-codegen.md) needs it to refresh at two thirds of a lifetime, so the SDK reports a response without one as malformed. |
| Largest message | 32 MiB is a crate constant because `listeners[]` has no field for it. |
| Token endpoint rate limits | They have no config key, so an operator cannot tune them. |
| `control.ui.enabled` | It defaults to `true`, which makes `control.public_url` required, in a release that serves no UI. Every fixture has to turn it off. |
| `ContentHash` in the SDK | `ostrel-sdk` does not re-export it, so a generated stub leaves `CallHeader.descriptor_hash` unset rather than make every user depend on `ostrel-proto` for one log field. |
| A runtime version check | A stub declares the runtime range it needs, and `ostrel-sdk` has nothing that checks it. |
| The registration an `Invocation` belongs to | The frame names none, so a responder routes by op: it refuses at build time to serve one op in two registrations of one Session, and cannot answer a frame it cannot read when it holds several, whose credit it used being unknown. Adding the registration to `Invocation` would lift both and is a wire change. [ADR 0087](adr/0087-one-session-for-every-contract-a-responder-serves.md). |
| Instance labels per registration | [§18.3](spec/18-responders.md) makes labels part of a registration, and the wire carries them only in the `Hello`, so the labels of a responder's registrations are merged into one set and a label two of them declare is refused. [ADR 0087](adr/0087-one-session-for-every-contract-a-responder-serves.md). |

## Smaller items

| Item | What is left |
|---|---|
| One task per reaper and sweeper kind | `Reapers` and `Sweepers` are neither `Send` nor `Sync`, because their function fields are not, so a node interleaves them on one task although [ADR 0077](adr/0077-core-reapers-sweepers-and-the-node-lease.md) describes one task per kind. A blocking section in any of them stops all of them. |
| A name for `frame_stream::CallerGone` | It now also covers a responder. Renaming it touches the assertions of the caller edge. |
| Which registration a build error is about | A responder of several registrations reports `GroupMissing`, a capacity of zero or an unknown op without saying which registration it was declared on. |
| The embedded node behind a testkit feature | `ostrel-testkit` depends on `ostrel`, so every crate that uses the testkit for contract fixtures alone links the whole node into each of its integration-test binaries, which grows the target directory by gigabytes. Putting the embedded node behind a testkit feature would let those crates link only the fixtures. Until then a crate keeps its testkit-using integration tests in one `tests/` file ([TESTING.md](TESTING.md)). [ADR 0089](adr/0089-testkit-an-embedded-node-a-test-starts-and-drops.md). |
| A type for the caller of a call log | `CallLogContext::caller` takes the client id and the tenant as two adjacent `&str`, which a call site can swap without the compiler noticing. Its callers in `ostrel-edge-grpc` read both from `Caller`, whose `client.id` and `tenant` are plain `String`s, so a newtype for each belongs with those identity types in `ostrel-auth` and changes every call site. |
| A JWKS fetch at startup | The startup sequence of [§6.4](spec/06-deployment-runtime.md) fetches the JWKS of the configured issuers, retried in the background, without blocking readiness. `run` has no such step: the key-set cache of each issuer fetches on the first token it is asked to check, so that token pays the fetch, and a fetch that fails is retried only by the next token. Nothing is lost while no issuer is configured, which is the case of every M1 node. It waits for the user tokens and the external edge of M4, which are the first callers with issuers to warm. |
| A port the serving and binary tests did not pick themselves | `tests/serving.rs` and `tests/binary.rs` take a port by binding `127.0.0.1:0` and letting it go, then name it in a config the node binds from. `serve` has no seam that reports the ports a node bound, as the embedded start has, so another process can take a port between the release and the node's bind. Picking ports with the node binding `:0` needs that seam on `serve`, or a retry of the whole test on `BindFailed`. |
