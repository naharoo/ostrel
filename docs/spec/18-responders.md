# 18. Responders: sessions, registrations, leases, capacity, progress

## 18.1 Session lifecycle

1. The responder SDK opens `Gateway.Session` (bidi) with `authorization: Bearer <client access token>` metadata.
2. Client → `Hello{sdk, sdk_version, protocol, capabilities[], instance_labels, resume?}`; node → `Welcome{session_id, node_id, capabilities[], lease_ttl, heartbeat_interval, token_expires_at, sdk_status}`. Capability negotiation per [§30.9](30-sdks-codegen.md).
3. Client → `Register{reg_ref, group, ops[], capacity, descriptor_set, descriptor_hash}`; all ops of one registration MUST belong to **one contract** (the descriptor set and hash are that contract's) [SD]; a process registers several times for several contracts or groups. Node → `Registered{reg_ref, reg_id}` or `RegisterFailed{reg_ref, reason, violations[]}`.
4. Client → `GrantInvocations{reg_id, n}` (additive); the node claims invocations while local credits > 0 ([§18.5](18-responders.md)).
5. Node → `Invocation{…}` ([§23.4](23-edge-grpc.md)); client → `Result{attempt_ref, …}`; node → `ResultAck{attempt_ref, accepted}`.
6. Every `heartbeat_interval`: client → `Heartbeat{in_flight[] {attempt_ref, progress?}}`; node → `HeartbeatAck{registrations[] state, attempts[] state}` where attempt state ∈ `RUNNING` (live, not stopping — current or not), `CANCEL_REQUESTED{reason}` (the attempt is **stopping**, for any reason: cancel, deadline, attempt/progress timeout, collect satisfied), `GONE` (the attempt has ended: its result was accepted or another attempt won, its lease expired, `StopGrace` expired, or the call is terminal).
7. Before token expiry: client → `ReAuth{access_token}`; node validates (incl. client registry check) → `ReAuthOk{expires_at}` or closes the Session with `UNAUTHENTICATED`. Tokens not renewed by expiry → Session closed (attempts keep running until their lease ends; the SDK reconnects with a fresh token and resumes).
8. Node → `GoAway{reason, reconnect_after}` (drain); the SDK reconnects elsewhere and resumes.
9. Graceful SDK shutdown: client → `Drain` (stop credits; the responder keeps running its handlers and reporting results as always), wait for in-flight handlers up to the responder's `drain_timeout`, then `Deregister` all and close. On a Session whose `Hello` and `Welcome` both list `drain_ack` ([§30.9](30-sdks-codegen.md)) the node answers `Drain` with `Drained`, after which no invocation arrives on it; there, only *closing the Session* waits for `Drained` (until it arrives the responder still accepts and runs any `Invocation` it is sent), and the wait is part of the `drain_timeout`: when the timeout runs out first the responder closes as it does when handlers outlive it. On a Session without `drain_ack` the responder does not wait for `Drained`, and an invocation the node claimed before it read `Drain` can still arrive until the Session closes. Handlers still running at drain timeout are cancelled and reported `RESPONDER_FAILED/DRAIN_TIMEOUT`.

## 18.2 Resume after reconnect

When a Session drops (node death, network, GoAway), the SDK reconnects to any node with `Hello.resume{previous_session_id, registrations[reg_id + definition], in_flight[attempt_ref]}`. The node:
- re-binds each registration to the new session (`register` with the same `reg_id` is idempotent; the registration's `node_id`/`session_id` are updated);
- refuses a registration whose `reg_id` names a live registration of another client, or that is defined with another group or other ops, as `RegisterFailed{PERMISSION_DENIED}` whose violation says why; the owner's registration is untouched, the other registrations of the resume are still re-bound, and the Session stays open ([ADR 0119](../adr/0119-selection-weighs-a-groups-room-a-foreign-resume-is-refused-and-a-session-takes-over-only-the-attempts-of-its-registrations.md)) [SD];
- calls `progress()` for the in-flight attempts with the new `session_id`/`node_id`, so fast-path cancel notifications reach the new node; attempts whose state is `GONE` are reported so the SDK can stop sending results for them; only a Session that holds the registration an attempt was claimed through (it just re-bound it), a registration of the client the attempt was claimed for, takes the attempt over, and an attempt named by any other Session is `GONE` to it and keeps its holder [SD];
- streaming attempts are not resumed ([§16.7](16-streaming.md)): the SDK aborts them locally.
Results for in-flight unary attempts are sent on the new Session as usual.

## 18.3 Registrations and leases

- A registration = `(client_id, session_id, group, ops[], capacity, labels)`, where `client_id` is the client that owns it and only that client may re-bind it to a new Session ([ADR 0097](../adr/0097-a-transition-says-what-it-made-and-a-registration-names-its-owner.md)); `reg_id` [SD: `r_` + UUIDv7] chosen by the node on first registration and reused on resume.
- Each op must pass `authz.serve` (CEL with `group` and `op` variables). Failure → `RegisterFailed{PERMISSION_DENIED}` for the whole registration [SD].
- The registration lease (`lease_ttl`) is renewed by heartbeats (`renew`). A dropped connection does **not** remove registrations; they expire after the lease unless resumed. Expired registrations stop being returned by `members()` (lazy) and are swept.
- Each claimed attempt has its own **attempt lease** (`lease_ttl`) renewed by heartbeats listing the attempt (`progress`). Expiry ⇒ `RESPONDER_LOST` ([§12](12-outcomes.md)) via the `ATTEMPT_LEASE` reaper.

## 18.4 Responder settings (narrow only)

Set in the SDK at `serve()` time ([§30.7](30-sdks-codegen.md)): `group`, which ops of a service to register (subset allowed), `capacity` (≤ `caps.max_capacity_per_session`), `drain_timeout` (SDK-local), `instance labels` (e.g. `version`, `zone`, `pod`; ≤ 16 labels, ≤ 256 B each [SD]). Validated at registration; they can only narrow what Ostrel sends (never change contract semantics). Labels are shown in the UI and stored on attempts; they are reserved for future zone-aware routing.

## 18.5 Capacity and credits (pull model)

- The SDK grants credits per registration up to `capacity − in_flight`; the node keeps a local credit counter per registration and calls `claim_invocations(reg_id, credits)` whenever (a) credits become available, (b) a dispatch notification for one of the registration's `(op, group)` queues (or the op's unassigned queue) arrives, (c) every `poll_interval` while credits > 0.
- The notification of (b) is a hint, and the poll of (c) is what makes a registration converge. A node subscribes to a registration's queues beside the frames of its responder and never inside a claim, as soon as the registration is answered and again at each claim tick of its Session until the subscription is open, waiting for it at most 250 ms, and claims for the registration the moment it is open, so that a call queued before it cannot be missed; a registration whose subscription fails or is not made in time is served without it, which the node says once in a warning, and is said to be woken again in an info line [SD]. One wake reads the notifications that wait, at most 64, and makes one claim, so a burst of calls is one claim and a burst larger than 64 is more than one [SD]. A Session whose responder sent `Drain` makes no claim on a notification [SD]. Every registration of a group with credits claims on each notification for its queues, so the registrations of one group race for it [SD].
- `claim_invocations` atomically pops eligible invocations across the registration's queues (fair rotation across ops [SD]), respecting `group_max_in_flight`, `avoid_session`, and queue expiry, and creates attempt assignments with leases. Busy responders simply do not claim, so load follows free capacity.
- Advertised credits are reported in `renew` and returned by `members()` for group selection and `OVERLOADED` decisions (approximate by design).

## 18.6 Results

`Result{attempt_ref, oneof{ payload | app_error | failure{detail, detail_code} | cancelled }}`. The node validates ([§9.12](09-registry.md), [§12.4](12-outcomes.md)), encrypts if needed ([§27](27-payload-encryption.md)), calls `complete()`, and replies `ResultAck{accepted}`. If the node cannot reach the backend, it replies `ResultAck{accepted: false, retry: true}` and the SDK retries delivery (possibly via another node) until the attempt state is `GONE` or acknowledged.

## 18.7 Progress and `progress_interval`

- `ctx.progress(percent?: 0–100, message?: ≤ 256 chars)` records progress; the SDK sends it **immediately** as an out-of-cycle `Heartbeat` frame carrying only that attempt, coalesced to at most one per second per attempt [SD]. `Invocation` carries the attempt's `progress_interval` and `attempt_deadline` so the SDK knows the constraints.
- The backend stores the last progress on the call record; callers that list `progress` receive `Progress` frames (gRPC) / `event: progress` (SSE), at most once per second per stream of a waiting party [SD] ([ADR 0145](../adr/0145-a-caller-that-lists-progress-is-sent-the-latest-report-of-its-call-at-most-one-a-second-on-every-stream-of-it.md)); the UI shows it.
- If `progress_interval` is set, each attempt has a `PROGRESS` expiry at `last_progress_at (or claimed_at) + progress_interval`. Automatic SDK heartbeats do **not** count as progress. On expiry: the attempt becomes **stopping** ([§11.10](11-call-lifecycle.md)) with outcome `RESPONDER_FAILED/PROGRESS_TIMEOUT` (executed UNKNOWN), and [§13.3](13-retries-redelivery.md) applies (retry only for ALO with `RESPONDER_FAILED ∈ retry_on`, via `Next::StopAndRetryAt`; otherwise `Next::Stop` and the pending outcome becomes final when the stop completes).
