# Deferred work

What was left out of a milestone on purpose, and what a later milestone or a later change has to pick up. It lives here, outside `docs/milestones/`, because that directory is deleted when the roadmap is done and these items outlive it.

**A change that defers something adds a row in the same change**, the way a change that adds a term updates the glossary. A row says what is missing, why it waits, who should take it, and what waiting costs. The change that does the work deletes the row.

The milestone in progress has taken its rows over: what M1 left for M2 is in [`milestones/M2.md`](milestones/M2.md), with the work package that closes each item, and is not repeated here. A work package of M2 adds a row here only for what waits for M3 or later.

A row sits under a milestone only where [§31](spec/31-milestones.md) puts the feature in that milestone. Anything else sits under **Not in any milestone**, or under the heading for what kind of work it is, and needs an owner before the milestone it belongs to is decomposed.

## Settle before the first release

Cheap now and breaking afterwards, because each changes a public type that users implement or depend on.

| Item | What is missing, and why it waits | Cost of waiting |
|---|---|---|
| Span ids | The call record holds only the caller's trace context and the attempt record has no span id, so the node cannot emit the spans of [§28.1](spec/28-observability.md) with ids allocated in advance. Either store a span id on the call and on each attempt, which changes the Backend port, both adapters and the conformance suite, or derive both from `call_id` and the attempt number, which departs from the spec's wording. [ADR 0085](adr/0085-observability-in-m1-what-is-measured-what-is-logged-and-what-waits.md) gives both options and their costs. [§31](spec/31-milestones.md) gives the decision to M3 and the spans themselves to M6; until they exist, logs carry no `span_id` and no span is emitted or exported. | Records written before the decision lack ids. |
| Progress report time | The `at` of a `Progress` report is never set: the responder side of the edge converts a heartbeat entry without stamping Backend time, so the frame carries none and two reports of equal content cannot be told apart ([ADR 0145](adr/0145-a-caller-that-lists-progress-is-sent-the-latest-report-of-its-call-at-most-one-a-second-on-every-stream-of-it.md)). Stamp it where a heartbeat becomes an `AttemptProgress`. | A caller cannot show when a report was made, and an unchanged report is never repeated. |
| A call started in the instant after its connection broke | A call an SDK `Client` starts in the instant after its connection broke can fail `UNAVAILABLE` with `executed: UNKNOWN` although it was never written, because the request is handed to the dying connection (hyper's "operation was canceled"); the SDK does not resubmit an unkeyed call. This is within the contract as written: a break before `Accepted` is resubmitted "only if the call has an idempotency key (field or SDK-generated header key); otherwise surface an `UNAVAILABLE`-class error (`executed` unknown)" ([§30.4](spec/30-sdks-codegen.md)), and "otherwise reports an `UNAVAILABLE`-class transport failure to the application (no blind resubmit)" ([§17.4](spec/17-cancellation-detach-attach.md)). What the spec does not say is whether a request the client can show it never wrote (rejected by the connection before any byte left) may be submitted again on a new connection, since nothing could have run. Owner: the maintainer; the decision is a product one and changes §30.4 and the SDK's transport. | A caller of an unkeyed call that is started just as its connection breaks sees an error where a second attempt would have succeeded. The end-to-end scenarios do not make such a call: a client whose node was killed is not used for a new call. |

## M3: streaming

| Item | What is missing, and why it waits |
|---|---|
| Streaming calls on a draining node | Step 4 of the drain in [§6.5](spec/06-deployment-runtime.md) ends them with `STREAM_INTERRUPTED` after `node.stream_drain_grace`, which nothing reads until streams exist, and nothing validates it against `node.drain_timeout`. |

## M4: users, tenancy and the gRPC edge

| Item | What is missing, and why it waits |
|---|---|
| Listener TLS | Refused at startup rather than half served. |
| User tokens | The data plane rejects every user token, so `ostrel dev` cannot accept unverified user claims as [§5.2](spec/05-binary-subcommands.md) describes. [ADR 0086](adr/0086-ostrel-dev-a-deliberate-hole-that-config-cannot-open.md). |
| User attributes in logs | No call carries any attribute until user auth exists. Those in spans come with the spans, in M6. |
| A quota keyed by `user.subject` | No call carries a user until user auth exists, so no end-to-end or core test can show a positive key from a user; the core pins that a call with no user is rejected when a quota is keyed by `user.subject`, because the key cannot be computed (`a_key_that_reads_the_subject_of_a_user_nobody_identified_rejects_the_call`). The scenario that two users of one client are counted apart is written with the user tokens. |
| Listener limits | `max_connections`, `max_concurrent_streams_per_connection` and `keepalive` of a listener are parsed and validated, and nothing applies them: a node serves every connection it is offered and sends no HTTP/2 ping. |

## M5: the HTTP edge

| Item | What is missing, and why it waits |
|---|---|
| The public HTTP+SSE listener | `ostrel-edge-http` is an empty crate, so port 7710 serves nothing and the SSE half of the drain of [§6.5](spec/06-deployment-runtime.md) has nothing to act on. A listener of kind `http` is refused at startup rather than half served. |

## M6: operations

| Item | What is missing, and why it waits |
|---|---|
| `ostrel ctl` | [§29.4](spec/29-control-plane.md), whole. It is a usage error today. |
| Auditing a malformed `Authorization` header on the control port | Only a token that verified and was rejected is audited. The audit log is M6. |
| The rest of the metrics of [§28.3](spec/28-observability.md) | The sampled gauges (`calls_in_flight`, `queue_depth`, `registrations`, `responder_free_credits`) and the edge counters (`connections`, `sessions`, `auth_failures`). The metrics for features that arrive later (`stream_items`, `kms`) come with those features. |
| OTLP export and exemplars | A node configured with either logs a warning that this release does nothing with it. |
| `log_payloads` | DEBUG payload logging of [§28.2](spec/28-observability.md). |
| `deploy/examples/` manifests | The spec marks the location `[SD]`. Nothing yet needs them. |
| One task per reaper and sweeper kind | `Reapers` and `Sweepers` are neither `Send` nor `Sync`, because their function fields are not, so a node interleaves them on one task although [ADR 0077](adr/0077-core-reapers-sweepers-and-the-node-lease.md) describes one task per kind. A blocking section in any of them stops all of them. |

## M7: security and the UI

| Item | What is missing, and why it waits |
|---|---|
| The UI | Nothing to enable without a login in `ostrel dev`. |
| Sweeping the `IN_FLIGHT` Dedup Records of a lost call | The Redis Backend treats an `IN_FLIGHT` record whose call record is gone, as after a failover that lost it, as absent wherever it reads it, and the next claim of its key replaces it. `sweep(Dedup)` deletes only expired `COMPLETED` records and stored answers, because nothing indexes an `IN_FLIGHT` record by time, so the record of a lost call whose key nobody claims again stays, one small hash each. [§14.4](spec/14-idempotency-dedup.md) says the sweeper checks them too. |

## Not in any milestone

| Item | What is missing |
|---|---|
| A cluster quota and an op quota of one name | A contract push refuses the terms of an op's own quotas and a name twice in an op, but cannot refuse an op quota that a cluster quota's glob also names: globs live in the node's config and contracts are pushed separately, so the clash is found at a call, which ends `REJECTED/POLICY_INVALID`, and a push of the clashing contract succeeds. A push that read the cluster's quotas would need the config at the control port. |
| Warming the JWKS caches at startup | Step 7 of [§6.4](spec/06-deployment-runtime.md) is met by a lazy fetch with background retry, but no node warms its caches. `ostrel-auth` has no prefetch. |
| A pending outcome that is another attempt's end is not replaced at the call deadline | At the call deadline a timer's pending outcome becomes `DEADLINE_EXCEEDED`, and a cancel at or after the deadline replaces nothing, but a pending outcome that is the end of another attempt stays whatever stands first ([ADR 0126](adr/0126-the-call-deadline-ends-the-yielding-of-a-timers-pending-outcome-and-a-cancel-after-it-replaces-nothing.md)). A party of a later own deadline of such a call can therefore read that outcome where the party of the call deadline was told `DEADLINE_EXCEEDED`. |
| A push does not sync the pushing node | `ContractPipeline::push` syncs the node's latest revisions before it writes and not after, so the node that took a push learns of its revision from the `contracts` notification or the next poll, and a responder that registers in that window is refused `NOT_FOUND`. The testkit's `Node::push` closes it for tests by following the push with a `check`, which syncs. The fix is a sync after a written revision in `ostrel-registry`, after which that follow-up goes. Waiting costs: a script that pushes and serves in one breath can fail now and then. |
| Admission rejections the end-to-end suite cannot reach | Each needs a contract or a config no scenario has: an op the listener does not expose (`NOT_FOUND`), an op marked invalid (`POLICY_INVALID`), a request from an SDK below the supported window (`SDK_UNSUPPORTED`), and a revision that was removed (a contract is never removed, and `descriptor_hash` is for diagnostics only). The refusals by name other than the idempotency key (quotas, retries, waiting, `AT_LEAST_ONCE`, Broadcast, a progress requirement, payload encryption) have no scenario here, because the work package that lifts each refusal writes the end-to-end test of the op it serves. |
| `attempts` of an attachment that gave up | The `DEADLINE_EXCEEDED` a node gives a party attached to a running call when that party's own deadline passes carries `attempts: 0`, although [§12](spec/12-outcomes.md) says `attempts` is the attempts made and the call it attached to made one. The end-to-end scenario of an attached duplicate whose deadline passes asserts the code, `executed` and detail code and leaves `attempts` out. The attachment would need the call's attempt count from the read that tells it to give up. |
| A typed answer of a contract push | `Node::push` of `ostrel-testkit` answers the human line `through_control` of `ostrel` returns, and its tests assert that wording. `ostrel` exposes the parsed content hash and diff summary nowhere public, so the typed answer needs `through_control` to return them (and the CLI to print from them). |
| A claim a node gave up on hides what it claimed | A reaper's claim that times out while the Backend does not answer is applied once it answers again, and hides the due entries it claimed from every other reaper for the claim hold (30 s), although no node holds them: a call whose responder lived through an outage ends `RESPONDER_LOST` or is redelivered up to 30 s after the Backend is back, and a call with a deadline inside that time ends `DEADLINE_EXCEEDED` first ([ADR 0114](adr/0114-the-node-retries-an-admission-as-the-calls-retry-rule-says-where-the-policy-retries-throttled-or-unavailable.md)). Shortening the hold, or a claim a node can repeat after an ambiguous answer, trades against the time an entry waits when its node dies. |
| The local rate decision after a Backend time that jumped ahead | A node decides a local rate quota at the latest Backend time it has read, and that only moves forward: a reading that jumps ahead and returns leaves the node's rate decisions at the jumped instant until real time catches up. Correcting it needs the node to tell a jump from a late reading. |

## Rules that sit in the wrong crate

Each is behaviour that works today, in a crate that should not own it. Moving one changes no behaviour, so each is a small work package or a rider on a milestone that already touches the target crate.

| Rule | Where it is | Where it belongs |
|---|---|---|
| A client-auth listener needs an `auth.client` section | A startup abort in `ostrel` | `ostrel-config`'s validation, so `config check` catches it in CI instead of at rollout |
| Turning an access token into a session token | Re-sequenced in `ostrel`, beside the same two mappings that identify a caller | `ostrel-core`, in the responders |
| The `payload` key document of `keygen`: its shape, key length, encoding and naming | `ostrel` | `ostrel-crypto`, which is empty until M7, which moves it |
| Reading the `(ostrel.op)` option, and deprecated-on-the-rpc-or-its-service | Written twice: private to `ostrel-registry`, and again in `ostrel-codegen` | `ostrel-proto` |
| The list of field names redacted from logs | `ostrel` | `ostrel-core` |

## Gaps in the spec, the config or the SDK

| Item | What is unsettled |
|---|---|
| Largest message | 32 MiB is a crate constant because `listeners[]` has no field for it. M5 adds the key. |
| Token endpoint rate limits | They have no config key, so an operator cannot tune them. |
| `control.ui.enabled` | It defaults to `true`, which makes `control.public_url` required, in a release that serves no UI. Every fixture has to turn it off. M6 settles the default. |
| `ContentHash` in the SDK | `ostrel-sdk` does not re-export it, so a generated stub leaves `CallHeader.descriptor_hash` unset rather than make every user depend on `ostrel-proto` for one log field. M8 re-exports it. |
| A runtime version check | A stub declares the runtime range it needs, and `ostrel-sdk` has nothing that checks it. M3 builds the check. |
| Instance labels per registration | [§18.3](spec/18-responders.md) makes labels part of a registration, and the wire carries them only in the `Hello`, so the labels of a responder's registrations are merged into one set and a label two of them declare is refused. [ADR 0087](adr/0087-one-session-for-every-contract-a-responder-serves.md). |
| An empty quota key applies no quota | [§26.1](spec/26-quotas-capacity.md) says a key that computes to `""` leaves the quota out of the call, and the core does exactly that (`a_call_nobody_identified_is_held_to_no_quota_keyed_by_who_calls`). The consequence is that a party nobody identified, or one whose key expression is empty for a call, is held to no quota that is keyed by who calls: an anonymous caller is not limited by a per-client rate or concurrency quota. It is the spec's `[SD]` and is left as written; M4 decides it in an ADR: callers with no client identity share one counter ([§31](spec/31-milestones.md)). |

## Scenarios of the first milestone that are not written

| Item | What is missing, and why it waits |
|---|---|
| A stop notice lost in a gap | The loss the node did not choose is not shown end to end: a `CancelAttempt` notice lost because the node's notification inbox overflowed or its pub/sub connection reconnected. `chaos_lost_cancel` shows the consequence for a notice the node drops by an intervention it runs itself (the handler is still stopped, with the reason, by the answer `CANCEL_REQUESTED` to the next heartbeat); the harness has no seam that overflows an inbox or reconnects the pub/sub connection of a node that keeps running, so no test can force the gap itself today. `a_stop_notice_lost_in_a_gap_changes_only_latency_because_the_heartbeat_still_says_cancel_requested` in `ostrel-core` pins that the heartbeat still answers `CANCEL_REQUESTED`, and F184 pins it on every Backend. Owner: the maintainer. |
| A drain longer than a node's lease | A node closes every Session and call stream at the start of a drain, so the drain lasts as long as the slowest open connection, and no client the harness has keeps one open: an idle connection, a Session and a call stream all end at once. Streaming calls ([M3](#m3-streaming)) are the first thing that can hold a drain open. |
| A user token on the data plane | The data plane answers a user token as unsupported until users exist ([M4](#m4-users-tenancy-and-the-grpc-edge)); the scenario of what the caller is told comes with them. |
| The rate limit of the token endpoint | It has no config key (see the table of gaps below), so a scenario can pin that it exists, not its number. |
| A half-open link of a caller or a Session | The SDK's reconnect on missed `Keepalive` frames and missed `HeartbeatAck`s needs a relay that stops forwarding without closing, which `Proxy::swallow` does, and shrunk intervals; neither scenario is written. |
| A deadline stop that trusts the responder's clock | The SDK stops a handler for its deadline by the attempt's deadline instant read against its own wall clock, so a responder whose clock is ahead of the node's by an attempt's timeout stops every handler at once and holds its cancellation until the node's own deadline ends the call `DEADLINE_EXCEEDED`. The node sending the time left, not an instant, removes it. |
| A scenario of a unicast call joined under an op that became a Broadcast | Unit tests pin that a caller that joined a call reads the call to learn whether it is a Broadcast, in both directions (`branches_test.rs`), and `joined_dispatch.rs` shows a Broadcast joined under an op that became a unicast call. The other direction is not visible on the caller's stream: a unicast call read as a Broadcast has no branches, so the caller is sent the same frames and the same `Final`, and the only difference is one more read of the branch results in the Backend, which no node counter shows. A scenario for it passed with the decision reverted, so none is kept. It waits for a counter of Backend reads on the nodes. Owner: the maintainer. |
| What a caller that joined a call is told in `Accepted` | The `Accepted` frame of a duplicate that joins a call by its idempotency key carries the current revision of the op and its current policy as resolved for this request (`revision`, `deprecated`, `effective_timeout`, `effective_max_attempts`, `effective_wait_for_responder`), not those of the call it joined, and its `deadline` is the admission time plus the caller's tightened timeout under that policy, not capped by the joined call's own timeout as the deadline of an Attach is. The spec says of such a caller only that it "becomes an attachment of the running call, with its own deadline" (idempotency table) and that a duplicate "has `its own admission time + its (tightened) timeout`" (deadlines and attachments), and defines `Accepted.deadline` as "this attachment's deadline"; it says nothing of the other fields for a joined caller, and the `Accepted` of an Attach carries none of them. Owner: the maintainer, who decides whether a joined caller is told the joined call's own values and a deadline no later than that call's. |
| A group whose only registrations are dead and still inside their lease | A group counts as live while any of its registrations holds its lease, so for up to a lease after the only Responder of a group was killed the selection of an `ANY` op can draw that group while another group serves the op. The call is then queued in a group queue no live registration claims. The lifecycle says that the unclaimed queued invocation is removed at its queue expiry with the attempt outcome `OVERLOADED` (the group has live registrations), executed `NO`, unless the call's deadline came first, which then decides the outcome; whether a retry selects a group again then depends on the op's retry rule, which this row does not establish. To reproduce: two groups serve one `ANY` op, kill the only Responder of one of them, and send calls until one is drawn to it, which stays `QUEUED` as described. `dead_group_member.rs` shows what holds: a group with a live Responder beside a killed one serves every call, with and without exact quotas. Open question for the maintainer: should `ANY` prefer a group whose registration was seen renewing. Owner: the maintainer (a product decision). |
| A running call of an op that became INVALID | The core tests show that a call whose op became INVALID is still cancelled by key and by call id, read and attached to on a listener that exposes it. Forcing it end to end needs a node whose configured caps the op breaks while the call runs: the push pipeline refuses a revision whose policy is invalid, the caps are node configuration read at start, `ConfigOptions` has no caps section, and a `Cluster` can start a node with other options only for the exposed labels (`spawn_node_exposing`), its launch settings being private. `Contract::with_op_options` writes the options of an op into a revision, but no revision an op is valid under can break a cap the pushing node reads. Owner: the maintainer; it needs a caps section in `ConfigOptions` and a `Cluster` method that starts a node on other settings. Nor is a listener that exposes an op only through a label no listener can serve covered, the node being unable to carry a second data listener. |
| A frame sent before the `Welcome` | A node refuses only a frame it has already read when it opens the Session; a frame that arrives a moment later reaches the open Session and is answered by its own rule (a second `Hello` is refused as such). No client can order its second frame before the node's read, so no scenario can pin the refusal for certain. `a_frame_a_responder_sent_before_its_welcome_is_refused` in `ostrel-edge-grpc` pins it, with the frame already queued. |

## Smaller items

| Item | What is left |
|---|---|
| A claim scans the invocations it skips | A claim reads, inside one script (Redis) or one lock (memory), every queued invocation it skips under a full group, an avoided Session or a group it may not claim for. On Redis the scan is unbounded and costs about 5 µs per skipped invocation: 0.18 ms behind none, 5 ms behind 1 000 and 54 ms behind 10 000, during which Redis serves no node ([`benchmarks/m2.md`](benchmarks/m2.md); the counting at the claim is the design of the ADR named *Group concurrency is a set of running attempts counted at the claim*, 0107). It is not closable in M2-4: bounding the scan changes the claim's contract, so it waits for the maintainer to say how (a bound per claim, an index per group, or a measurement point). |
| A name for `frame_stream::CallerGone` | It now also covers a responder. Renaming it touches the assertions of the caller edge. |
| Which registration a build error is about | A responder of several registrations reports `GroupMissing`, a capacity of zero or an unknown op without saying which registration it was declared on. |
| The embedded node behind a testkit feature | `ostrel-testkit` depends on `ostrel`, so every crate that uses the testkit for contract fixtures alone links the whole node into each of its integration-test binaries, which grows the target directory by gigabytes. Putting the embedded node behind a testkit feature would let those crates link only the fixtures. Until then a crate keeps its testkit-using integration tests in one `tests/` file ([TESTING.md](TESTING.md)). [ADR 0089](adr/0089-testkit-an-embedded-node-a-test-starts-and-drops.md). |
| A type for the caller of a call log | `CallLogContext::caller` takes the client id and the tenant as two adjacent `&str`, which a call site can swap without the compiler noticing. Its callers in `ostrel-edge-grpc` read both from `Caller`, whose `client.id` and `tenant` are plain `String`s, so a newtype for each belongs with those identity types in `ostrel-auth` and changes every call site. |
| A JWKS fetch at startup | The startup sequence of [§6.4](spec/06-deployment-runtime.md) fetches the JWKS of the configured issuers, retried in the background, without blocking readiness. `run` has no such step: the key-set cache of each issuer fetches on the first token it is asked to check, so that token pays the fetch, and a fetch that fails is retried only by the next token. Nothing is lost while no issuer is configured, which is the case of every M1 node. It waits for the user tokens of M4, which are the first callers with issuers to warm. |
