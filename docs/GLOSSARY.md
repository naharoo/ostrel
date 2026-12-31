# Glossary — the ubiquitous language of Ostrel

This file is the single source of truth for Ostrel's vocabulary. Humans and agents use these terms, with these meanings, in code (type, function, module and variable names), tests, logs, metrics, docs, commit messages, PRs and conversation.

Rules:

- Use the term exactly as defined. In code, use the idiomatic casing of the same words: **Exchange Pattern** → `ExchangePattern` / `exchange_pattern`; **Dedup Record** → `DedupRecord` / `dedup_record`.
- Never use a banned synonym (table below), not even in comments, test names or local variables.
- A concept that has no term here does not get an invented name in code. Add the term to this file first (in the same change), with a one-sentence definition, then use it.
- Changing a definition or renaming a term is a product decision: write an ADR in [`adr/`](adr/README.md) and update the spec and code in the same change.

## Banned synonyms

| Do not say | Say |
|---|---|
| provider, server, callee, worker | **Responder** |
| scatter, fan-out | **Broadcast** |
| shape, mode (of a call's message flow) | **Exchange Pattern** |
| broker, store, storage, database (for the shared-state adapter) | **Backend** |

The allowed uses of "provider" are **Key provider**, the implementation of the `KeyProvider` port that wraps and unwraps DEKs (`static`, `aws-kms`), and **Provider (OpenTofu)**, the plugin of a platform in OpenTofu; it never names a party that serves calls.

## Topology

| Term | Definition |
|---|---|
| **Ostrel** | The application (gateway). |
| **Node** | One Ostrel process (one k8s pod). Has a unique `node_id` generated at startup [SD: `n_` + UUIDv7]. |
| **Cluster** | All nodes sharing one Backend. |
| **Shard** | One independent engine behind a Backend, with a clock of its own; a Backend of one shard behaves as before. |
| **Slot** | One of 1024 divisions of the key space, the first 10 bits of the SHA-256 hash of a key; the call id of a call carries the slot of its keys. |
| **Slot map** | The assignment of every slot to one shard, owned by Ostrel, as contiguous ranges. |
| **Home shard** | The shard that holds what belongs to no call: contracts, keys, the audit log and node records; the shard of slot 0. |
| **Designated shard** | The shard that enforces one group limit or exact quota, the shard of the hash of its limit key, so that the calls of the limit reserve on one shard. |
| **Shard endpoint** | The `backend.redis.shards` entry that names where one shard is; its place in the list is the shard's index. |
| **Reservation** | A hold taken on one shard for a step that needs the answer of another shard before it commits. |
| **Per-shard time** | The time one shard's clock reads. A time is stamped on the shard that stores it, from a duration, or derived from a time that same shard returned; no transition compares times read from two shards. |
| **Room** | The places a group claim may take on a shard for the ops of a group limit, which the router grants after it holds the limit's lock; it is good for a time of the claiming shard's own clock. |
| **Admission fence** | The mark a reclaimed reservation leaves on the shard of its call, so that an admission arriving after the reclaim is refused. |
| **Claim anchor** | The mark `anchor:{claim}` that a claim id leaves on the first shard of its visit order, taken as `Open` by one router (`AnchorOwner`) with `open_claim_anchor` before any shard claims and written `Held` or released with `settle_claim_anchor`; it names which shards may hold entries under the id and is the serialisation point of the id across routers. |
| **Op closure** | The mark `closure:{op}` that a contract deletion leaves on every shard with `close_ops`, owned by that deletion (`ClosureOwner`) and held for a lease: the shard refuses, as not executed, the admission of calls of a closed op until the deletion reopens it with `reopen_ops`. A closure whose lease passed stays until it is reopened, taken over or cleared, and an admission that meets it asks the home shard whether the contract stands; the home shard then ends every closure of the op there, of any owner, so that a rival deletion running meanwhile fails and is retried. |
| **Credit keeper** | The shard that counts the free credits of one registration, the shard of the hash of the registration id; a claim takes its credits there before its attempts start. |
| **Lock token** | The holder name one send of a claim presents when it takes a group limit's lock, so that a send again can neither re-take nor free the lock an earlier send holds. |
| **Backend** | The pluggable adapter holding all shared state and moving invocations, results and stream items. One concept; adapters declare **Capabilities**. Adapters: `memory`, `redis`, `postgres`. |
| **Listener** | One edge transport endpoint (a bound port speaking one protocol). Kinds: `grpc`, `http`. |
| **Edge** | All data-plane listeners together. |
| **Registry** | Ostrel's built-in store and validator of contracts. |
| **Data plane** | Everything involved in calls: listeners, call processing, backend. |
| **Control plane** | Admin API, built-in UI, CLI (`ostrel ctl`) and MCP endpoint; served on the control port. |
| **Dev node** | The node `ostrel dev` runs: no authentication, the in-memory Backend, loopback addresses only, and a banner that says so. Reachable only through that subcommand, never through config. |
| **Embedded node** | A dev node a program runs inside itself, as `ostrel-testkit` does for a test: loopback ports the operating system picked and reports back, a clock the program holds, no banner. It stops, and releases its ports, when it is shut down or dropped. |

## Configuration

| Term | Definition |
|---|---|
| **Structural validation** | The checks of a parsed cluster config that span fields or sections (required-if rules, uniqueness, cross-references, value ranges), run without I/O; each broken rule is a **violation** reported at its config key, all of them together. |
| **Config duration** | A whole number of milliseconds written in the Ostrel duration grammar (`250ms`, `30s`, `1h30m`, `7d`), as in config keys, contract options and the duration headers (`ConfigDuration`). |
| **Op glob** | A pattern over OpIds in config (`groups.overrides[].ops`, `quotas[].ops`) in which `*` matches any run of characters, including `.` and `/`, e.g. `acme.orders.v1.*`. |
| **Quota** | A limit on the calls of an op that share a key the quota's CEL expression computes for the call: a **rate** (GCRA) or a **concurrency** limit of calls in flight. The cluster's `quotas` that match the op and the op's own all apply; a call that any one refuses is `THROTTLED`. A quota whose key is empty for the call does not apply to it. |
| **Exact quota** | A quota the Backend enforces atomically inside `admit` (`mode: exact`, the default). |
| **Local quota** | A quota each node enforces for its **share** with no Backend round trip (`mode: local`): approximate, and held only by the node's memory. |
| **Share** | What one node of a cluster of N live nodes may admit of a local quota: its rate divided by N, its burst divided by N and rounded down, its concurrency limit divided by N and rounded up; a burst or a concurrency share is never below one, and a rate share has no floor. |
| **Local ledger** | What a node keeps of its local quotas in memory: per rate key the arrivals of the calls it admitted, per concurrency key the calls holding a slot, and for each call whose admission is not over what it took, so that it can be given back exactly; `LocalLedger` in code. |

## Participants

| Term | Definition |
|---|---|
| **Client** | Any process connected to Ostrel through an SDK (or HTTP). Identified by `client_id`. |
| **SDK** | The library a Client reaches Ostrel through; every RPC names the one it comes from in `ostrel-sdk: <name>/<semver>`, and the binary and every SDK share one semver line. |
| **Support window** | The SDK minors a release of Ostrel serves: supported, deprecated (served, and reported to the responder in its `Welcome`) or unsupported, which is rejected `SDK_UNSUPPORTED`. |
| **Caller** | Role: a client invoking operations. |
| **Responder** | Role: a client serving operations. A process may be both caller and responder. |
| **Handler** | Responder code that executes one operation. |
| **Drain timeout** | How long a draining Responder waits for its Handlers, set in the SDK when it starts serving; a Handler still running then is stopped and its attempt ends `RESPONDER_FAILED/DRAIN_TIMEOUT`. |
| **HandlerError** | What a Handler returns instead of a response: a declared error of its op, which may be marked retryable and carry a message, the report that the Handler stopped because its attempt was cancelled, or an undeclared error: any other error the Handler returns, which ends the call `RESPONDER_FAILED` without the error reaching the Caller, and leaves the Responder serving. |
| **Declared error** | An error an op's contract names, returned by its Handler through a **HandlerError** and delivered to the Caller as `Completion::Declared`, with its message and retryable flag. |
| **Held cancellation** | A cancellation a Handler returned after the SDK stopped it for the attempt's own deadline while the node had asked nothing: the attempt stays in flight, keeping its lease and its place among the attempts the Responder holds, until the node asks it to stop (the cancel is then acknowledged) or says it is gone (the cancellation is dropped). |
| **Principal** | An authenticated identity (a client, an end user, or a control-plane user). |
| **Session** | A responder process's long-lived `Session` stream to one node. |
| **Responder instance** | One Session; identified by `session_id`; its registrations carry the labels. |
| **Instance label** | A name and value a responder instance declares in its `Register` (`version`, `zone`, `pod`, …); shown in the UI, kept on every attempt the instance claims, and what an Instance preference matches. |
| **Instance preference** | The instance labels a unicast call prefers its claimer to carry (`group_selection.prefer_instance_labels`) and how long (`prefer_instance_wait`, in Backend time) a registration that lacks them passes the call over before taking it like any other: it orders a claim and never narrows it. A redelivery and a reselection keep it. |
| **Resume** | A reconnecting responder re-binding its registrations and its in-flight attempts to a new Session, keeping each `reg_id`. |
| **Re-auth** | A responder renewing its Session's access token before it expires; a token not renewed by then closes the Session `UNAUTHENTICATED`. |

## Contracts

| Term | Definition |
|---|---|
| **Contract** | One protobuf package with a major version suffix (e.g. `acme.orders.v1`), registered with its dependency closure. |
| **Revision** | One accepted version of a contract within its major version. Has a monotonically increasing number and a content hash. |
| **Canonical descriptor set** | A contract's encoded `FileDescriptorSet` in canonical form (source info removed, `json_name` populated, files sorted by name, deterministic encoding); what the registry stores and codegen embeds. |
| **Revision number** | A revision's number within its contract: 1 for the first accepted push, one more for each later one, never reused, even after the contract is deleted. |
| **Change sequence** | The Backend's global count of contract changes (revision writes and deletions), 0 before the first; nodes fetch the contracts changed after the sequence they last saw. |
| **Content hash** | `sha256:` followed by the lowercase hex SHA-256 digest of a canonical descriptor set; identifies a revision's content. |
| **Service** | A protobuf `service` in a contract. |
| **Operation (op)** | One `rpc` in a service. Identified by **OpId** `<package>.<Service>/<Method>`. |
| **Exchange Pattern** | `REQUEST_RESPONSE` (unary), `REQUEST_STREAM` (server-stream), `STREAM_REQUEST` (client-stream), `CHANNEL` (bidi). Derived from the `stream` keywords. Prose form: request-response, request-stream, stream-request, channel. |
| **Op Policy** | The effective settings of an op, resolved from layers. |
| **Policy layer** | One source of Op Policy values: built-in defaults, cluster defaults, service defaults, op options, group overrides or caller options, merged in that order; a higher layer wins for every field it sets. |
| **Source layer** | The policy layer that supplied a field of an effective Op Policy (`builtin`, `cluster`, `service`, `op`, `group_override`, `caller`), shown in the UI and Admin API. |
| **Source (of a request)** | Who a request to the control port comes from: its peer, or, where the peer is one of `control.trusted_proxies`, the right-most `X-Forwarded-For` hop that is not a trusted proxy. The audit record's `ip` and the limit on refused credentials name it. |
| **Refused credential** | A bearer token the control port does not accept, an `Authorization` header that is not a bearer token, or a UI sign-in the issuer or the browser got wrong. Each spends one of its source's allowance of the token endpoint's limits; a valid token, a request with no credential and a 403 spend none. |
| **Cap** | A hard upper bound in `config.caps` on an Op Policy field or Responder setting; a value above it is rejected, never clamped. |
| **Semantic rule** | A rule every op's effective Op Policy must satisfy before its contract is accepted (`ALO_REQUIRES_UNARY`, `RETRY_SAFETY`, …); breaking it is an **error**, which rejects the contract and marks an already registered op INVALID, or a **warning**, which names a setting that is ignored. |
| **Rule code** | The immutable name of a semantic or breaking-change rule, reported with every violation of it; never renamed, renumbered or reused. |
| **Group override** | An entry of `groups.overrides` that sets `group_max_in_flight` for one group of the ops its op globs match. |
| **Declared error** | An application error message type listed in an op's `errors` option. |
| **Undeclared error** | An application error a responder returns whose type the op does not declare; it ends the attempt `RESPONDER_FAILED/UNDECLARED_ERROR`. |
| **Breaking change** | A difference from one revision of a contract to the next that a breaking-change rule (`FIELD_DELETED`, `RPC_TYPES_CHANGED`, …) forbids within a major version; reported with its rule code and element path. |
| **Structural diff** | Every message, field, enum, enum value, service, op and option that one revision of a contract has and another has not, or has differently, as the Admin API lists them beside the breaking changes. |
| **Reachable type** | A message or enum reached from an op's request, response or declared errors, directly or through fields; only reachable types are compared for breaking changes. |
| **Element path** | Where in a contract something is, written with descriptor element names: `acme.orders.v1.Order.id`, `acme.orders.v1.State.STATE_OPEN`, `acme.orders.v1.Orders/Create`, `acme.orders.v1.Orders/Create#ostrel.op.retry.retry_on`. |
| **Contract pipeline** | The steps a contract check or push runs in order (parse, ownership, link, naming, options, semantic rules, CEL, caps, servability, breaking-change check, then the write for a push), stopping at the first that fails. |
| **Ownership rule** | An entry of `registry.ownership`: a package prefix and a CEL `allow` over the `control` identity; the rule of the longest prefix a package starts with decides who besides an admin may push it. |
| **Control role** | A control-plane principal's role (`viewer`, `operator`, `admin`), resolved from `auth.control.roles`; only an admin pushes without an ownership rule, forces a push or deletes a contract. |
| **Audit record** | One entry of the audit log: what happened (`action`), the actor (surface, subject, client id, address), the target, the details, the outcome (`accepted`, `denied` or `unconfirmed`) and the trace id; written for every write of the Admin API whether it was allowed or refused, kept for `audit.retention`, then removed by the `Audit` sweep. |
| **Operator** | The holder of the `operator` control role, or a control principal acting as one; an operator's cancel ends a call with `by` `control:<subject>`, needs no `authz.cancel`, and is recorded with its reason. |
| **Admission refused ahead of the Backend** | An admission a node refuses `UNAVAILABLE/BACKEND_NOT_CONFIRMING` before any Backend command, because its last three attempts went unconfirmed; one admission a second is let through as the probe until an attempt is confirmed. |
| **Probe** | The one admission a node sends to a Backend it refuses admissions ahead of, once a second, to find out whether the Backend confirms again; the first admission after the node began to refuse is one. Any confirmed attempt ends the refusals. |
| **Admission queue** | The bounded First-In-First-Out queue of a node in which an admission waits for a place under the admission cap; one that arrives when it holds `node.admission_queue_bound` admissions is refused `UNAVAILABLE/ADMISSION_QUEUE_FULL`, and one whose deadline has passed before it leaves it is refused `UNAVAILABLE/ADMISSION_DEADLINE_PASSED`, both `executed: NO` before any Backend command. Renewals, completions and claims never wait in it, though they share the Backend's transport with the admissions that do not wait. |
| **Admission cap** | `node.admission_max_in_flight`: how many admission tries of a node are in flight to the Backend; the admission queue feeds the gap when one ends. It counts admissions only, never renewals, completions, claims or the follow-up commands of an admitted call, and it does not divide the Backend's transport (its pool or connections) among them. |
| **Unconfirmed write** | A write of the Admin API after which the Backend failed in a way that may have applied it: answered 503, recorded `unconfirmed` (never `denied`), and `ostrel ctl` leaves with 3. |
| **Discovery route** | `GET /api/v1/login` on the control port: it tells anyone the issuer and client id of `auth.control.cli` (its scopes, and its `audience` where the file sets one), asks no token and is not audited, so that `ostrel ctl login` learns where to log in. |
| **Forced push** | A push by an admin with `force: true` that overrides the breaking changes of the new revision, except removing an op in use; stored with the revision's `forced` flag. |
| **Servability** | Whether an op can be called through a visibility label it exposes: some Listener serving the label supports the op's exchange pattern and dispatch; an unservable label rejects a push (`NOT_SERVABLE`) and makes a loaded op unusable through that label. |
| **Loaded revision** | A revision as a node holds it: its own descriptor pool and every op re-validated against the node's config, valid or INVALID with its reasons. |
| **INVALID op** | An op of a loaded revision whose options no longer read, or that breaks a semantic rule or a cap under the current config; calls to it are rejected with `POLICY_INVALID`. |
| **Unreadable** | What a call is told when the revision it ran under has been deleted by the revision sweep: nothing of it is validated or transcoded by another revision, so a result is never told by a revision it was not produced under. |
| **Schema validation** | Checking a payload against its message type of the call's revision: its size limit, its decoding and the enforced subset of the `buf.validate` (protovalidate) rules on its fields; rules outside the subset are ignored with a push warning. |
| **Responder compatibility** | Whether a responder's contract can serve the ops it registers: each exists in both it and the latest revision, and one of the two is free of breaking changes towards the other. |

## Codegen

| Term | Definition |
|---|---|
| **Codegen plugin** | `protoc-gen-ostrel`, the `protoc` and `buf` plugin that writes a contract's Stubs from a `CodeGeneratorRequest`; one invocation writes the Stubs of one contract. |
| **Stub** | The code the codegen plugin writes for one contract: a client and a Handler trait per Service, the Error Union of every op, the op constants a Responder names its subset with, and the embedded Canonical descriptor set with its Content hash. Written per language; never edited by hand. |
| **Error Union** | The generated type holding exactly the Declared errors of one op: a caller decodes it, and a Handler returns it. Whatever else ends a call is an Interruption. |
| **Handler trait** | The trait a Stub writes per Service, which a Responder implements: one method per op, taking the Ctx and the decoded request and answering with the op's response or its Error Union; its provided method turns the implementor into the handlers a Responder serves. |
| **Ctx** | What a Handler is told about the invocation it serves (the call, attempt, deadline, identities, metadata) and tells back while it runs (progress, and whether it was stopped, and why); only the SDK's runtime builds one. |
| **Messages path** | Where the standard message generator of a language put a contract's message types, which a Stub names its request, response and Declared error types through (`rust_messages_path` for Rust). |
| **Runtime requirement** | The range of SDK versions a Stub declares it was generated for, within the one version line the binary and every SDK share. |

## Routing

| Term | Definition |
|---|---|
| **Group** | A named set of responder registrations for an op. Calls are load-balanced within a group. Different groups are independent. |
| **Registration** | A responder's declaration "this session serves ops {X, Y…} in group G with capacity C". Identified by `reg_id`; it keeps the SDK its Session declared. |
| **Lease** | Time-bounded liveness of a registration or an attempt, renewed by heartbeats. |
| **Heartbeat** | Periodic Session frame renewing leases and reporting in-flight attempts. |
| **Credits** | Number of additional invocations (or stream items) a receiver is willing to accept. |
| **Advertised credits** | The credits a registration last reported, kept by the node holding its Session and stored by `renew`; `members()` sums them per group for group selection and `OVERLOADED` decisions, and they are approximate by design. |
| **Dispatch** | How a call is routed: **Unicast** (one responder in one group) or **Broadcast** (one responder in each group of a membership snapshot). |
| **Group selection** | For unicast: how the group is chosen: `ANY`, `PREFERRED`, `TARGETED`. |
| **Pinned group** | The group a `TARGETED` call is fixed to at admission, from the op's CEL target or the caller's `target_group` option; kept on the call record, so every node, a reaper included, dispatches the call to that same group. |
| **Candidate group** | A group that group selection may choose for a call: one its mode admits with ≥1 live registration, and with advertised credits > 0 unless no admitted group has any. |
| **Branch** | In a broadcast, the part of the call delivered to one group. |
| **Collect Policy** | How broadcast branch results determine call completion: `ALL`, `FIRST_OK`, `QUORUM(n)`. |
| **Membership snapshot** | The set of groups with ≥1 live registration for an op at dispatch time. |
| **Group in-flight set** | The attempts of one op that are live in one group and whose lease has not passed; `group_max_in_flight` bounds it. Its members are the group's **places**: a claim takes a place, and every end of the attempt gives it back. |
| **Unassigned queue** | The queue of an op not tied to a group, used while waiting for a responder; any group's registrations (or only `allowed_groups`) may claim from it. Its group text is `*`. |

## Execution

| Term | Definition |
|---|---|
| **Call** | One logical request by a caller. Identified by `call_id` [SD: `c_` + UUIDv7]. Has a **Deadline**. |
| **Invocation** | One delivery of (a branch of) a call to one responder. |
| **Attempt** | A numbered invocation of a call/branch: `attempt = 1, 2, …`. Identified by **AttemptRef** `(call_id, branch, attempt)`; `branch` is the group name for broadcast and `""` for unicast. |
| **Retry** | A new attempt started by Ostrel because of the outcome of a previous attempt, per the op's retry policy. |
| **Retry timer** | The wait on the `Clock` port of the node that ended an attempt with a retry, until the retry's instant, after which the node dispatches it. A fast path beside the `RetryDue` reaper, which stays what guarantees the retry; one per backing-off branch, dropped when the node stops. |
| **Redelivery** | A new attempt started because the previous attempt's lease expired (`AT_LEAST_ONCE` only). |
| **Current attempt** | The attempt of a call/branch whose number equals `current_attempt`, the number most recently assigned by first dispatch, a retry schedule or a redelivery. |
| **Stopping** | State of a running attempt that Ostrel has decided to end (deadline, cancel, attempt/progress timeout, collect satisfied): cancel sent; ends when the handler stops or its lease is lost, optionally bounded by `stop_grace`. |
| **Outcome** | How an attempt, a branch, or a call ended. |
| **Pre-claim outcome** | The outcome of an attempt no responder claimed — `NO_RESPONDERS` or `OVERLOADED` — decided at dispatch, at queue expiry or at wait expiry. It is the attempt's outcome, which the retry algorithm then decides on. |
| **Claim grace** | `housekeeping.claim_grace`: the time an unclaimed invocation waits in its queue at least, because advertised credits are approximate; the queue expiry of a dispatch is never earlier than a claim grace from now. |
| **Headroom** | The time a retry must leave before a call's deadline to run in: a *retry headroom*. |
| **Continuation** | What a transition that ends an attempt is told to do next, decided by the core's one retry rule: `Final`, `RetryAt`, `Redeliver`, `Stop`, `StopAndRetryAt` (`Next` in code). The Backend applies it only inside its own transition and only where the attempt is still the one it was decided for. |
| **Led to** | What the end of an attempt led to in one transition, which the transition's answer names so that a node counts a retry or a redelivery from the answer alone: `Nothing`, `Retry { outcome }` or `Redelivery { group }` (`LedTo` in code, `led_to` of a move). Not a **Continuation**, which is what a transition is told to do. |
| **Dispatch plan** | What a dispatch is of: a unicast call, a Broadcast that has no branch yet, or one branch of a Broadcast that backed off for a retry (`DispatchPlan` in code). |
| **Wake** | The dispatch of the calls waiting for an op that a node makes when it accepts a registration of the op, through the Backend's listing of calls by op and state; best effort, the `Wait` reaper being the guarantee. |
| **Waiter** | The in-memory entry of the admitting node for a call that waits for a responder and is delivered at most once (unicast or Broadcast): call id, op, end of the wait, and whether the node renews the call's `Wait` entry. A node holds at most `WAITER_CAP` of them; a call beyond the cap waits for the `Wait` reaper alone, and a node that dies leaves its calls to the reaper of another node. |
| **Wait lease** | The due time of a held call's `Wait` entry while its node holds a waiter for it: two recheck intervals (`wait_recheck_interval`) from the last renewal, capped at the end of the wait. The node renews it at every pass, the leases of the waiters it holds sent to the Backend in batches of at most `WAIT_BATCH_BOUND` entries, each its own step; a node that stops renewing lets it come due, and the `Wait` reaper of any node takes the call over. |
| **Stop notice** | The notification on `Node(node_id)` that an attempt held by one of the node's Sessions must stop; the node reads the call and sends the responder a `CancelInvocation` (`StopNotice` in code). |
| **Call watch** | The notification subscription a party waiting on a call holds on `Call(call_id)`, which wakes its reads before the poll interval (`CallWatch` in code). |
| **Idle read** | A read of a call a party waits on that found nothing: no answer and nothing to send the party, such as a branch or a progress report; a read that found any of it starts the count again. While the party's call watch is delivering, each one doubles the wait for the next, from the poll interval up to 30 s (`after_idle_reads` of the attachment in code). |
| **Queue wake** | What a node gives one registration of a group on a notification of a queue the group may claim from, so that it claims at once instead of at its poll: one per op and group, passed on by a claim that took something, by a claim that took nothing but passed over an invocation another registration of the group may take, and by a registration that cannot use it (`QueueWakes` in code). |
| **Queue expiry** | When an unclaimed invocation leaves its queue (`queue_expires_at`), after which its attempt ends with a pre-claim outcome, unless the call's deadline has passed first. |
| **Wait expiry** | When a waiting call stops waiting for a responder (`wait_until`), after which its attempt ends `NO_RESPONDERS`, unless the call's deadline has passed first. Its `Wait` expiry entry is due at the end of the wait, or earlier at a re-check that makes a reaper look at the call again. |
| **Executed** | Whether a handler ran: `NO`, `YES`, `UNKNOWN`. |
| **Deadline** | Absolute time by which a call must complete: `admitted_at + timeout`. |
| **Attach** | Joining an existing call (by `call_id`, or via the dedup record of an idempotency key). |
| **Re-attach** | Attaching again after a connection loss. |
| **Detach** | Stopping waiting for a call without affecting it. |
| **Cancel** | Requesting that a call stop, for every attached party. |
| **Attachment** | One party waiting on a call; has its own deadline. |
| **Call handle** | What an SDK gives a caller of a call Ostrel accepted: the call id, the deadline, and the wait that re-attaches through a broken stream until the call answers or its deadline passes. |
| **Completion** | How a request-response call ended as its caller reads it: the response, an error the op declares, or a failure. |
| **Interruption** | The reason an SDK stood in for Ostrel when no `Final` frame of a call reached the caller, because the call never left the SDK or the result could not be read; it fixes the outcome and the `executed` the caller is told. |
| **Idempotency Key** | Caller-provided (field or header) key identifying a logical request. |
| **Dedup Scope** | String identifying the owner namespace of idempotency keys (e.g. a tenant). |
| **Dedup Window** | How long a dedup record lives after admission. |
| **Dedup Record** | Backend record mapping `(op, scope, key)` to a call and request hash. |
| **Delivery mode** | `AT_MOST_ONCE` or `AT_LEAST_ONCE`. |
| **Conversation** | What a listener holds with the party of an accepted call until the call settles or the party leaves: it opens the watch of the call while reading, reads the call, sends the branches before the outcome, the progress reports and the keepalive, reacts to a drain and cancels the call of a caller that left. It is written once in `ostrel-core` (`call_conversation`) as an event source, and each listener frames what it sends. Not the stream a Responder keeps with its node, which is a Session. |
| **Party link** | The `PartyLink` trait of a Conversation: what the party of an accepted call is sent, what it sends and the stream it holds, which a listener implements over its own framing (gRPC frames, SSE events). |
| **Departure** | A caller found gone from its call: it detached, closed its stream or a write to it failed. One rule on both listeners decides what it is taken for: the call of a streaming caller is cancelled `CANCELLED/CALLER_DETACHED`, unless the node was draining when the caller was found gone, since a drain cuts connections and the drain then ends the call instead. |
| **Telling** | The revision a call ran under, held as what a listener needs of it (`CallTelling`): whether the op is deprecated there and how the call's result and declared error are told as JSON. A result is always told in the revision of its own call, never in the latest. Not the verb: an outcome or a result is *told* to a caller. |
| **Long stream** | An `Invoke` or an `Attach` stream of a gRPC listener: it stays open for as long as its call is waited on, unlike a unary RPC, so a listener bounds how many one user holds. |
| **Stream slot** | What one user holds on one gRPC listener of one node for each of its open long streams; the listener allows a user at most a fixed number of them and refuses the next long stream `RESOURCE_EXHAUSTED`. Not the **place** of a group's in-flight set, and not a step of a stream frame. |

## HTTP edge

| Term | Definition |
|---|---|
| **Call resource** | What `/v1/calls/{call_id}` names on an `http` listener: the status of a call, read and optionally waited on, its cancel (`:cancel`) and its event stream (`/events`). It exists for a call the party may see; a call that is unknown, not exposed or not visible to it is `404`. A call resource that exists is `200` whatever the outcome, which is data of the body. |
| **Problem document** | The body of an HTTP answer to an outcome that is not `OK`: RFC 9457 `application/problem+json` carrying the outcome, built in one place from the one mapping of outcome to status. |
| **Long-poll** | A `GET` of a call resource with `Prefer: wait=N` (at most 60 s): it answers when the call's state or cancel flag differs from the first read, or when the wait runs out, with what it last read. A progress report alone does not end it. |
| **Event stream** | A call told as server-sent events: `GET /v1/calls/{call_id}/events`, or an invoke that asks for `text/event-stream`. Its data is JSON whatever the request was. When the node drains, the event stream of a request-stream ends with `final` `STREAM_INTERRUPTED`, since it cannot be resumed, and any other is told `reconnect` with the call id. |
| **Following a call** | Reading the Conversation of a call as an event stream: the current state first (`accepted`, or `final` for a call that ended), then `progress`, `branch` and `final` events. Following is the HTTP edge's way of attaching, and is allowed only for the calls an Attach is. |
| **Preflight** | The `OPTIONS` request a browser sends before a cross-origin request. A listener with CORS answers it before authentication, since the browser sends no `Authorization` on it. |

## Security

| Term | Definition |
|---|---|
| **Client auth** | Workload authentication. Ostrel is the OAuth 2.0 authorization server (client credentials grant). |
| **User auth** | On-behalf-of end-user authentication. Ostrel is a resource server for external OIDC issuers. |
| **Control auth** | Authentication for the control plane. Ostrel is a resource server (and OIDC relying party for UI login). |
| **Client registry** | The Clients allowed to obtain access tokens, with their labels and authentication methods, loaded at startup from `auth.client.clients` and `auth.client.clients_files`. |
| **Federation entry** | A trusted external issuer of client assertions (`auth.client.federation`), whose CEL `condition` and `client_id` map an assertion's verified claims to a registered Client. |
| **Client assertion** | An external JWT a Client presents at the token endpoint instead of a secret (RFC 7523 JWT bearer), verified against its federation entry. |
| **Token endpoint** | `POST /oauth2/token`, where a Client obtains an access token with the client credentials grant. Served with the authorization server metadata and the JWKS on listeners with `serve_oauth` and on the control port; rate limited node-locally per source IP and per `client_id`. |
| **Trusted proxy** | A network in a listener's `trusted_proxies`. A request whose peer is a trusted proxy counts as coming from the right-most `X-Forwarded-For` hop that is not one. |
| **Access token** | The short-lived JWT Ostrel issues to a Client (RFC 9068, `typ: at+jwt`) and validates on every data-plane request. |
| **Signing key** | A key Ostrel signs access tokens with: exactly one is `active` (signs), any number are `verify_only` (still validate, and are published in the JWKS during a rotation). |
| **Attributes** | Normalized identity values extracted from tokens via CEL mappings (`user.subject`, `user.tenant`, …). |
| **Secret reference** | A `*_env` (environment variable) or `*_file` (file path) config key naming where a secret is read from; raw secrets never appear in the config file. |
| **Tenant** | String attribute resolved per call by a configurable CEL expression. `""` if none. |
| **Authorization rule** | A CEL bool expression deciding whether a party may call (`authz.call`), serve (`authz.serve`) or cancel (`authz.cancel`) an op; absent from the contract, the `auth.authz.default_*` rule applies. A rule that cannot be evaluated denies. |
| **Call role** | What the party of an accepted call's stream is to the call (`CallRole` in code): it made the call (`MadeTheCall`: its admission created it) or attached to it (`Attached`: an `Attach` stream, or an `Invoke` that joined a call by its idempotency key). It decides who judges a cancel sent on that stream: the maker's is never refused by `authz.cancel`, an attached party's is judged by it. |
| **Standing** | Where a call stands (`Standing` in code, the state of a call alone): its state, whether a cancel was requested and, for a call that has ended, the name of its outcome code. It is all that the answer to a cancel carries for a party the cancel rule admits and the attach rule does not. |
| **Attach rule** | The fixed rule for `Attach` and `GetCall`: the creating client, or a party in the call's non-empty dedup scope. |
| **Anonymous caller** | A caller with neither a client id nor a dedup scope; denied attach and cancel whatever the rules say. |
| **DEK** | Data encryption key: a random key that encrypts payloads at rest, stored in the Backend wrapped by a master key and identified by `dek_id` [SD: `d_` + UUIDv7]. |
| **Key provider** | The implementation of the `KeyProvider` port in `ostrel-crypto` that makes a DEK and wraps it, or unwraps a wrapped one: `static` (master keys from the config) or `aws-kms` (AWS KMS, behind a build feature). `crypto.payload_encryption.provider` names it; `none` is no encryption. |
| **DEK scope** | What one DEK serves, set by `crypto.payload_encryption.aws_kms.dek_scope`: `cluster`, `tenant` or `tenant_op` (the default). A node holds one current DEK per scope and rotates it after `dek_rotation.max_age` or `max_uses`; with `tenant_keys` the scope also chooses the master key. |
| **Envelope** | What the Backend holds in place of a protected payload when encryption is on: a version byte, the provider, the `dek_id`, a random nonce and the AES-256-GCM ciphertext with its tag. Its associated data names the call, the op, the **Purpose** and the item's sequence, so an envelope moved to another call, purpose or position fails to open. |
| **Purpose** | The kind of field an envelope seals (`Purpose` in `ostrel-crypto`): `request`, `result`, `app_error`, `item_up`, `item_down`, `metadata`, `forward`, `token` or `user_attributes`. It is part of the envelope's associated data. |
| **Payload seal** | The core's one path from a protected field to the Backend and back (`PayloadSeal` in `ostrel-core`): it envelopes each protected field before the Backend sees it and opens it after it leaves, and passes every payload through unchanged where no key provider is configured. The Backend never learns a key. |
| **Payload inspection** | An admin's read of one call's request or result as JSON (`GET /calls/{id}/payload`, and the "reveal" of the UI), allowed only where the op is **inspectable** in the revision the call ran under, always audited as `payload.viewed` whether it was allowed or refused, and never offered over MCP. |
| **Inspectable** | The op option, off by default, that allows **Payload inspection** of the op's calls; a call of an op that is not inspectable cannot be revealed by any role. |
| **Session cookie** | The UI's login state: an encrypted and signed cookie (`__Host-ostrel_session` behind TLS) that holds the person's subject, issuer, control attributes, the session's start and end and a CSRF secret. The node keeps nothing for it; the key is `control.session.cookie_key_env` or `_file`. |
| **CSRF token** | The value a state-changing request of the UI (a form or an htmx POST) carries beside the **Session cookie**, bound to the CSRF secret the session holds; a POST without it, or with another session's, is refused and audited. |
| **CEL environment** | Where a CEL expression appears (attribute mapping, `authz.call`, `idempotency.scope`, …); it fixes the expression's variables, result type and what an evaluation error means. |
| **Contract expression** | A CEL expression from a contract's IDL options (`authz.*`, `idempotency.scope`, `group_selection.target`, quota `key`), compiled at contract push; the others are config expressions, compiled at config load. |
| **Default-request probe** | The one evaluation of a contract expression at push, against a request with every field at its default and empty identities, that surfaces type errors the compile-time check cannot see. |

## Lifecycle mechanics

| Term | Definition |
|---|---|
| **Live attempt** | An attempt that has been claimed and has not ended (current or not, stopping or not). |
| **Pending outcome** | The outcome Ostrel has decided for a call/branch while one of its attempts is still live (stopping). It becomes the final outcome when no live attempt remains. |
| **Decided outcome** | Broadcast only: the call-level outcome fixed as soon as the Collect Policy's condition holds. From then on the call is finished for callers, although branch cleanup may continue. |
| **Policy snapshot** | The effective Op Policy after caller tightening, stored in the call record at admission; every later decision about the call uses it. |
| **Admission** | The steps a call passes before it runs: the caller is authenticated, the op is resolved, the payload and the metadata are checked, the op's rules are evaluated, the policy is tightened and the call is admitted in the Backend. |
| **Detail code** | Machine-readable refinement of an outcome, e.g. `ATTEMPT_TIMEOUT`, `PROGRESS_TIMEOUT`, `INVALID_RESPONSE`. |
| **Sanitized detail** | A human-readable string from a responder as a caller may see it: control characters removed, then cut to 1 KiB at a character boundary, so no stack trace survives. |
| **Expiry entry** | A record in the backend's claimable expiry index that must cause an action when its time passes; one per `ExpiryKind`. |
| **Reaper** | Node task that claims due expiry entries of one kind and performs the resulting transition (active expiry). |
| **Claim ttl** | How long a claimed expiry entry stays hidden from every other reaper (the visibility timeout of the expiry index); an entry whose reaper died comes due again when it passes. Prose also calls it the *claim hold*. |
| **Pass** | One round of a reaper (its claim answered and every entry it claimed handled or left for its claim ttl, whether or not an entry was due) or of a sweeper (its sweep answered); counted per kind by `ostrel_reaper_passes_total` and `ostrel_sweeper_passes_total`. |
| **Node lease** | Time-bounded liveness of a node, renewed by its own `node_heartbeat` and given up by `node_leave`; its `NodeLease` expiry entry is what makes a node that stopped heartbeating count as dead. |
| **Stored result** | What a completed call keeps for attachments until `result_retention` has passed since it completed: its final outcome, with the response of an `OK`; `StoredResult` in code, read with `result`. |
| **Sweeper** | Node task that deletes records past their `expires_at` (passive expiry; an optimization, never needed for correctness). |
| **Dispatch watchdog** | The `Dispatch` expiry entry created at admission so a call can never stay `ADMITTED` if its node dies. |
| **Notification** | A hint published by the Backend on a channel when state changes. Never the source of truth; every consumer also polls. |
| **Notification channel** | Where the Backend publishes notifications: `Contracts`, `Membership`, `Queue{op, group}`, `Call(call_id)` or `Node(node_id)`; `Channel` in code. Not to be confused with a stream channel or the `CHANNEL` exchange pattern. |
| **Polling-only** | A node on a Backend whose **Capabilities** say `notifications: false`: it never subscribes, every waiting party polls at `poll_interval`, and no poll is ever doubled by delivery. |
| **Listen URL** | The optional direct URL of `backend.postgres.notifications` that the Postgres adapter's `LISTEN` connections use instead of the main URL, so notifications stay on while the command connections go through a transaction pooler. |
| **Route** | How the Postgres test and bench harnesses let a node reach the server: direct, through PgBouncer with notifications off, or through PgBouncer with a direct **Listen URL** (`Route` in code). |
| **Clock** | The port that gives time: Backend time to adapters without a clock of their own (the in-memory Backend), and the instants a node reads and waits on for the durations that decide what it does (`now`, `sleep_until`). `SystemClock` in production, which never reads earlier than its previous reading plus the monotonic time since it, and `ManualClock` in tests, which only moves forward. |
| **Sleeper** | A wait on an instant of a `Clock`, made by `Clock::sleep_until`: it ends once the clock reads that instant or later, and at once when it already does. A `ManualClock` ends a sleeper only when it is moved to reach the instant, never by real time. |
| **Stand-still clock** | The clock of a cluster of the end-to-end harness on a manual clock: it reads the time its clock file was made plus the offset a scenario has advanced, and does not move between advances. |
| **Capabilities** | Flags a Backend adapter declares (`native_expiry`, `notifications`, `durable`, `multi_node`, `max_value_bytes`); they degrade behaviour gracefully, never change semantics. |
| **Client capability** | A named optional feature of the Gateway protocol (`streams`, `progress`, `resume`, …) that a caller lists in the `ostrel-capabilities` metadata of an RPC and a Responder in `Hello.capabilities`; a feature is used only where both sides list it, and a node refuses a streaming op to a client that does not list `streams`. Not a Backend adapter's **Capabilities**. |
| **Conformance suite** | The executable specification of Backend behaviour; an adapter is correct iff it passes it. |
| **Backend factory** | What an adapter gives the conformance suite to create a fresh Backend, reading time from an injected `ManualClock`, for every conformance test; `BackendFactory` in code. |
| **Fault injection** | Making a Backend fail the way networks and nodes do (unavailable for N calls, duplicated calls, claims whose claimer dies, dropped notifications) so the conformance suite can test recovery; done by `FaultyBackend`, a decorator around any adapter. |
| **Layout version** | Version of the Backend's data layout, written by `ostrel migrate` and checked at node startup. |
| **Stream channel** | Per-direction (`up`: caller → responder, `down`: responder → caller), ordered, bounded log of a streaming call's items in the Backend. |
| **Grant** | The credit a receiver gives a sender on one **Stream channel**, in items and in bytes. The Backend's `grant` is cumulative (it keeps the larger of what is stored and what is given); the wire's `Credits` frames are additive and the node that grants a channel keeps the total (`ChannelGrants`). The initial grant is the **Stream window**, lowered by `initial_credits` and `initial_credit_bytes`. |
| **Stream window** | `window_items` and `window_bytes` of a streaming op's `stream` policy: the most a sender may have sent beyond what its receiver has taken, and the initial **Grant** of each direction. Not a rate-limit, quota or backoff window. |
| **Idle timeout** | `idle_timeout` of a streaming op: a stream with no item appended in either direction for this long ends `DEADLINE_EXCEEDED` (`IDLE_TIMEOUT`). Its clock starts at the claim of the call. Not the **Drain timeout** or a call's deadline. |
| **Stream drain grace** | `node.stream_drain_grace`: how long a draining node lets its streaming calls run before it ends them `STREAM_INTERRUPTED`; it is always shorter than the `drain_timeout`. |
| **Stream violation** | An item of a stream that breaks the op's policy (over `max_item_bytes`, past `max_items`, or one that does not decode or validate); the stream ends with `REJECTED` for a caller's items and `RESPONDER_FAILED` for a Responder's (`ResolveReason::StreamViolated`). |
| **Item** | One message on a stream channel, numbered by a contiguous `seq` starting at 1 per direction. |
| **Half-close** | One side ending its sending direction of a stream (an `END` marker on its channel). |
| **Drain** | Graceful shutdown of a node (or a responder SDK): stop accepting work, move clients elsewhere, then exit. |
| **Drained** | The frame a node sends a Responder's Session once, in answer to its first `Drain`, when the Session's `Hello` lists `drain_ack`: every invocation the node claimed for the Session before it read `Drain` has been sent before it, and none follows it. A Session without `drain_ack` is sent nothing, and `Drain` stops its claims all the same. |
| **Claim replay window** | How long the Backend can still return what a claim returned (`CLAIM_REPLAY_WINDOW`, 60 s, on the node's monotonic reading from the first try): within it a claim sent again with the same claim id and `max` gets the same invocations; after it the node gives the claim up and the attempt leases recover what it took. |
| **Claim pass bound** | `CLAIM_PASS_BOUND`, 256: how many entries of one queue a claim passes over, skipped or deleted as stale, before it stops and says so with a continuation; an entry it takes is never counted. |
| **Claim continuation** | Where a claim that stopped at the bound left each queue it read, as opaque text the adapter chooses and checks, naming the registration. It is in the answer and in the request of the next claim of the same loop, part of the request's identity; the Backend stores nothing of it, and a claim without one starts at the head of every queue. |
| **Unanswered claim** | A claim whose answer the node never learned (`Ambiguous` or `Internal`): it may have taken invocations, so the node repeats it as made, at each claim tick, until it is answered or its claim replay window has passed. A drain sends `Drained` only once no claim of the Session is unanswered. |
| **Resubmission** | A Caller's SDK submitting a call again after a break before `Accepted`, which it does only for a call its contract marks resubmittable: an `AT_LEAST_ONCE` op that has an idempotency key source, within a window and a count of submissions. The resubmission joins the first call through its Dedup Record. |
| **Progress report** | What a running attempt says of itself (a percent and a message): the call's record keeps the latest, and a Caller that lists `progress` is sent it as a `Progress` frame. |
| **Progress window** | The one second within which a stream is sent at most one progress report; a report held back by it is sent when the window opens. |
| **Branch result** | What one branch of a Broadcast ended with (its group, outcome and response): the Backend reads every ended branch's result as it stands, and a Caller that lists `broadcast` is sent one as a `branch` frame for every branch of `Final`. |
| **Decided snapshot** | The branch results as they stood when the Broadcast's outcome was decided: a result that arrives later does not change them, and they are what `Final` carries. |
| **Moved frame** | The `InvokeServerFrame` `Moved` message a draining node sends a Caller on a request-response call: after `Accepted` it says to attach elsewhere; before `Accepted` it is a break before acceptance. It is not the Backend's **Moved**. |

## Observability

| Term | Definition |
|---|---|
| **Call context** | The fields a node's log line carries while the node works on a call (`trace_id`, `call_id`, `op`, `group`, `attempt`, `client_id`, `tenant`, `outcome`), set by the `call` span; `CallLogContext` in code. |
| **Span** | What a node or an SDK says of a finished piece of a call, in OpenTelemetry's terms: the admission, the call, an attempt, a handler. A node's call and attempt spans are made by whichever node ends the call or the attempt, from the span ids stored in the call's record and the Backend's times. |
| **Span sink** | Where a node hands each span it finishes: the core describes a span as plain data and gives it to the sink the composition root fills, so that the core knows no telemetry library and a node with no collector drops every span. |
| **Sampler lease** | The one lease of the Backend that makes one node at a time read the cluster's counts and expose the four sampled gauges (`ostrel_calls_in_flight`, `ostrel_queue_depth`, `ostrel_registrations`, `ostrel_responder_free_credits`). A node that does not hold it exposes none of the four. |
| **Sampled trace** | A trace whose spans are exported: a call inherits the decision of the caller's trace flags, and a trace a node starts is sampled when its id falls under `observability.otlp.sample_ratio`. A call whose trace is not sampled exports nothing from any node or SDK. |
| **Span exporter** | The part of a node that queues finished spans, drops and counts what does not fit, and sends the rest to the collector over OTLP; a drain flushes it within a slice. |
| **Collector** | The OpenTelemetry endpoint named by `observability.otlp.endpoint`, which receives the spans over OTLP, gRPC or HTTP. |
| **Exemplar** | The trace id a sampled call's `ostrel_call_duration_seconds` observation carries as the label `trace_id` when `observability.metrics.exemplars` is on; it is served only in the OpenMetrics exposition, which a scrape gets when its `Accept` asks for it. |
| **Cluster counts** | What the Backend answers to `cluster_counts()` in one step: the calls in flight by op, the invocations each queue holds, and by op and group the live registrations and the credits they last advertised. The holder of the **Sampler lease** reads them and exposes the four **sampled gauges** (`ostrel_calls_in_flight`, `ostrel_queue_depth`, `ostrel_registrations`, `ostrel_responder_free_credits`), which carry no `node` label. |
| **Audit log** | The one writer of **Audit records**: a log line with `target = "ostrel::audit"`, always, and the Backend's audit stream when `audit.store_in_backend` is on. A record the Backend cannot store is reported on the log and refuses nothing. |
| **Forced removal** | An operator's `DELETE` of a registration: the registration makes no new claim and its attempts in flight finish under their leases. It bars nothing, so the Session may register again. |
| **Bulk cancel** | An operator's cancel of the calls a filter names, at most 1,000 cancels over at most 10,000 calls looked at; its record says how many it cancelled and whether there were `more`. |
| **Canonical config** | The one rendering of a node's effective config (every default applied): JSON with sorted keys and no whitespace, each secret as the `*_env` or `*_file` key that references it. Its **Config hash** is `sha256:` and the SHA-256 of it in hex, which `node.started` records and `GET /config` serves. |
| **Credentials cache** | The file of `ostrel ctl login` (`~/.config/ostrel/credentials.json`, mode 0600 in a directory of 0700) that keeps one login per control plane URL, with the issuer that issued it. `OSTREL_TOKEN` wins over it. |
| **Inert section** | A config section a node accepts and does nothing with in a release that has not built what reads it, listed once in `INERT_SECTIONS` in `ostrel-config`: a node warns once at start for each one the file sets, and `ostrel config check` prints `SECTION_INERT`. This release has none, so the list is empty. |
| **Reaper kind**, **Sweeper family** | A reaper (one of the eleven kinds) or a sweeper (one of the nine families, labelled `sweeper:<family>`) that runs on a task of its own with its own interval and jitter, so a slow pass of one stops no other; a node withdraws `TasksRunning` for a kind that cannot be kept running. |
| **Given up** | The state of a reaper kind or sweeper family that panicked more than five times within a minute, or ended while the node served: it is started no more, `ostrel_housekeeping_given_up` counts it, the node is not ready (`TasksRunning` withdrawn), and the node ends itself over it unless it was already stopping, in which case a kind given up while it drains does not turn the stop into an abort. |
| **Draining** | What a node is from the first step of its shutdown: not ready, and ending when its connections are gone. Its `draining` flag is published with its counts at each renewal of its lease, so `GET /nodes` shows it at most one heartbeat late. |
| **Ready grace** | `node.ready_grace`: how long a node that has marked itself not ready (`/readyz` answers 503) goes on accepting connections on its data listeners before it stops accepting, on the node's `Clock`. The housekeeping and the node's lease run through it, and `node.drain_timeout` begins when it ends. |
| **Release image** | The image `ghcr.io/naharoo/ostrel:<version>`: distroless static, user 65532, `serve` as its command, built for linux/amd64 and linux/arm64 from the two static musl binaries when the maintainer pushes the tag `v<version>`. |
| **Release check** | `just release-check`: builds `-p ostrel` for release and fails unless `ostrel version` reports `test_clock` and `profiling` off. |
| **Metered Backend** | The Backend of a node wrapped so that every method call is timed and counted and the end of an attempt or of a call is measured once the transition that made it applied; `MeteredBackend` in code. |
| **Moved** | (Not the **Moved frame**.) What a Backend transition reports it made: whether it made the change itself or an earlier send of the same request had (`Made`), the states the call and its attempts left and entered, and the outcomes they ended with; a node counts an outcome once, when it reads one that is new. |
| **Rig** | What one run of a benchmark of `ostrel-bench` measures: the nodes, their Backend, a caller of them, and a way to start Responders. |
| **Local rig** | A rig the harness starts itself: nodes as child processes it pins to CPUs and reads through `/proc`, on a Redis container or the memory Backend. |
| **Remote rig** | A rig the harness only reaches: an already-running cluster, measured through its data, control and ops endpoints, its credentials and the Backend's address. The harness starts no node and reads no process of one. |
| **Bench environment** | The deployment in `deploy/bench/aws/`, built by OpenTofu in an AWS account, that a remote rig measures: one ECS service of three tasks, one on each of three dedicated hosts, ElastiCache for Valkey, and the bench host the harness runs on. |
| **Provider (OpenTofu)** | (Not a **Responder**, nor a **Key provider**.) The plugin that gives OpenTofu the resource types of a platform (`hashicorp/aws`, `hashicorp/random`), and what `mock_provider` replaces in a `tofu test`. The word is OpenTofu's, in `deploy/bench/aws/` and the documents about it, and means nothing else there. |
| **Fence** | In a test harness, a line a test sends a Responder process that the process answers with the same line once it has handled every line before it, so the test knows the process has seen them. |
| **Owning client** | The client that owns a registration, recorded when it is made: only that client re-binds the registration to a new Session. |
| **Replay** | A request the Backend finds already made, as a transition sent again after its answer was lost: it moves nothing and its answer says so. |
| **Scrape** | A read of `/metrics` on the ops port. A gauge that is sampled rather than measured along the way, such as the invalid ops of the registry, is read at it. |
| **Seed** | In a chaos test, the number from which the schedule of a scenario is drawn: what is hit (the victim) and at which observed point, never at which time. The same seed gives the same schedule. |
| **Interference** | In a test harness, what a scenario arms on a node through files the node reads: dropping every notification of one kind or holding every Backend `dispatch`, each acknowledged by the node in a line the scenario waits for. A node honours it only where its scenario asks. |
| **Local slice** | The part of a group's live registrations and advertised credits that belong to the node asking `members` (`local_registrations`, `local_credits` of `GroupInfo`): a two-way split of the totals, empty for a node that holds none. |
| **Dispatch-and-claim** | The one atomic Backend step (`dispatch_and_claim`) that dispatches a call to the group of a named registration on the asking node and claims that one invocation for it, or else only dispatches and says why (`NotClaimed`). |
| **Seat** | A registration of a Session on this node, as the node's dispatch sees it (`LocalSeats`): the place a call dispatched to the registration's group may be claimed for in the same Backend step. The Session enrols it with a channel of `LocalDelivery` and the registration's **Unpromised credits**, and it is withdrawn when the enrolment drops. A seat is reserved only with a slot of the channel and one of those credits. |
| **Unpromised credits** | The credits of a registration held on its node that no claim of its Session asked for and its seat did not take (`UnpromisedCredits`): the one ledger the Session's claims and its seat spend from. A claim in flight, or one whose answer is unknown, holds the credits it asked for until its answer is booked; a seat's reservation holds one until it delivers or drops. |
| **Unfinished chain** | A run of one registration's claims that each stopped at the bound and go on from one another, begun by a wake that a claim stopping at the bound made: its own claims that stop at the bound wake no one unless they passed over an invocation another registration may take, so a backlog a group cannot take is read a bounded number of times while what only some registrations may take still reaches them. |
| **Locality weight** | `housekeeping.local_group_weight`: the extra draw shares an `ANY` call gives each eligible group whose credits the admitting node holds; zero is the uniform draw. A weight, never a filter. |
| **Local completion wake** | The hint a node gives its own parties of a call when it records a result for it itself (`LocalCallWakes`), beside the Backend's notification and the poll, which stay the guarantee. |
| **Control Store** | Where the native Backend keeps the control plane (contracts, data keys, audit, cluster identity) so that it survives a stop of every node: a port inside the native Backend's crate with a Postgres adapter, written in transactions that keep no session state and never used to notify. It holds no call data and is not a Backend. |
