# 20. In-memory backend (`ostrel-backend-memory`)

- All state in one `parking_lot::Mutex<State>` [SD] (or `tokio::sync::Mutex`; methods are short and never await while holding the lock). Each method runs entirely under the lock ⇒ atomic.
- Clock: the `Clock` port (`trait Clock { fn now(&self) -> Ts; fn sleep_until(&self, until: Ts) -> Sleep<'_>; }` with `SystemClock` and `ManualClock`, tests advance it) is defined in `ostrel-backend`; the memory adapter takes one by injection.
- Expiry indexes: `BTreeMap<(Ts, ExpiryId), ExpiryKind>` per kind; `claim_expired` moves entries to `now + claim_ttl` and marks each with the claim that hides it; a repeat of the claim returns the entries still marked with it and changes nothing, and `release_expired` moves them back to `now`; a claim is remembered until its hold lapses.
- Queues: `VecDeque` per `(op, group)` plus unassigned per op.
- Group in-flight set per `(op, group)`: the attempts running there, counted against the call each time and so never stale ([ADR 0107](../adr/0107-group-concurrency-is-a-set-of-running-attempts-counted-at-the-claim.md)).
- Notifications: each subscription has its own bounded inbox; publishing delivers to every open subscription of the channel, and a full inbox drops its oldest event. Lossy by nature (tests also exercise polling).
- `sweep` deletes expired records (no native expiry) — capability `native_expiry = false`. It is never given the registry's revision retention, so it refuses to sweep `Revisions` ([ADR 0066](../adr/0066-expiry-sweeping-results-and-notifications-in-the-backend.md)).
- The forwarded token of a call is a field of the stored call (and of a Broadcast's head, branches and call-level record) beside its record; the one step that completes a call, or a Broadcast, drops it ([ADR 0267](../adr/0267-a-forwarded-token-is-a-field-of-the-call-record-of-its-own-and-the-backend-deletes-it-when-the-call-becomes-terminal.md)) [SD].
- Capabilities: `notifications: true, durable: false, multi_node: false`.
- Used by `ostrel dev`, unit/integration tests, and SDK test kits.
- Stream channels: one ordered log per `(call, direction)` with its grant and counts, kept in the same state; a `read` drops the entries before its seq; `sweep(Streams)` deletes the channels of calls that ended a minute ago and of calls no longer held ([ADR 0240](../adr/0240-a-stream-channel-keeps-its-accounting-with-its-call-and-an-append-is-judged-in-one-order.md)) [SD].
