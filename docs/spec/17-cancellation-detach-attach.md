# 17. Cancellation, detach, attach

## 17.1 Entry points

| Surface | Form |
|---|---|
| gRPC, in-stream | `Cancel{reason}` client frame on the call's own `Invoke`/`Attach` stream |
| gRPC, standalone | `Gateway.Cancel(CancelRequest{selector, reason})` |
| HTTP | `POST /v1/calls/{call_id}:cancel` (body `{reason}`), `POST /v1/ops/{op}:cancel` (body `{idempotency_key, reason}`) |
| Control plane | `POST /api/v1/calls/{id}:cancel`, bulk `POST /api/v1/calls:cancel` with filter `{op?, client_id?, tenant?, state?}` |
| SDK | `CallHandle.cancel(reason)`, `client.cancel(call_id, reason)`, `client.cancelByKey(op, key, reason)` |

`CallSelector = CallId(call_id) | IdempotencyKey(op, key)`; for the key form the scope is computed from the requesting caller's identity (so a caller can only target keys in its own scope). Consequently cancel-by-key needs the identity that defines the scope (e.g. a valid user token for the default user-based scope); the creating-client rule ([§17.2](17-cancellation-detach-attach.md)) is not what decides a cancel by key: the op's `authz.cancel` decides it, applied to the call the key names. SDKs therefore keep the `call_id` from `Accepted` and prefer it; cancel-by-key is the fallback for callers that never received `Accepted` [SD limitation]. The node reads the live Dedup Record of `(op, scope, key)` and the call it names, applies the op's `authz.cancel` to the party and that call, as for a call id, so a rule that refuses the party answers `NOT_FOUND` too, and then cancels the call by its call id ([ADR 0112](../adr/0112-the-core-reads-writes-and-scopes-an-idempotency-key-and-answers-a-duplicate-from-what-admit-says.md)); the call can end or change between the node's read and the cancel, and the cancel then answers as a cancel by call id does. The Backend's own cancel by key, which takes the scope the node computed and cancels the call the live record names in one atomic step, is not what the node calls, because the authorization needs the call first; a key of another scope or op, an unknown or expired key, and the record of a call that is lost name no call (`NOT_FOUND`) and change nothing; a `COMPLETED` record answers the finished call's outcome as a no-op ([ADR 0109](../adr/0109-a-cancel-by-key-is-the-cancel-of-the-call-a-record-names-and-the-event-stream-of-a-node-is-the-one-the-port-has.md)). A cancel by key of a call no attempt claimed completes it `CANCELLED` and releases its record ([§14.6](14-idempotency-dedup.md)), so the same cancel sent again finds no record and is `NOT_FOUND`; the call id answers the outcome. On the wire `NOT_FOUND` of a cancel by key means that no call this party may cancel holds the key in its scope now (the key is unused, or held in another scope, or held by a call whose cancel rule refuses the party, and the answer does not say which); a caller must not read it as "the call has ended" or as "the call did not exist": the answer to the first cancel by key carries the call id (`CancelResponse.status.call_id`), and a caller that must read the outcome of the call it cancelled reads it by that id.

## 17.2 Authorization

`authz.cancel` CEL (environment [§25.6](25-auth.md) with variables `call` = target call summary incl. `scope`, `tenant`, `client_id`; `caller` = requesting identity incl. its computed `scope`). Default ([ADR 0038](../adr/0038-attach-and-cancel-by-creating-client.md)):

```cel
(caller.client.id != "" && caller.client.id == call.client_id) || (caller.scope != "" && caller.scope == call.scope)
```

i.e. the same workload that created the call (no user token needed — important for long calls whose user token has expired), or a party in the same scope. Control-plane users with role `operator` or `admin` can always cancel.

## 17.3 Semantics

1. **Idempotent**: cancelling a terminal call is a no-op returning its final outcome.
2. **Before any claim** (`WAITING`, `QUEUED`, `BACKOFF` with no attempt ever claimed): the queued invocation is removed atomically; the call becomes `COMPLETED(CANCELLED, executed NO)` — guaranteed nothing ran (or will run).
3. **Running**: `cancel = {requested_at, reason, by}` is set on the record and the running attempt becomes **stopping** ([§11.10](11-call-lifecycle.md)) with pending outcome `CANCELLED`. All attachments are immediately answered `CANCELLED` (executed UNKNOWN) and stop waiting. The responder is notified:
   - **fast path**: a notification to the node holding the attempt's session (`attempts[].node_id`), which sends `CancelInvocation{attempt_ref, reason}` on the Session;
   - **guaranteed path**: every heartbeat ack carries the attempt's state, including `cancel_requested`, so a responder that moved to another node learns within one heartbeat interval. A node that missed the notification (it connected late or lost its connection) loses nothing but time: the heartbeat answer carries the reason of the latest stop.
   A party is answered `CANCELLED` once, when it reads the call during the stop (at once when its node hears the call changed, at its next poll at the latest) and keeps that answer; a winning result of the stopping attempt reported before the attempt ended any other way is then the outcome of the call, and `GetCall`, an attach and a duplicate read it from then on ([ADR 0122](../adr/0122-a-party-is-answered-the-pending-outcome-of-a-stopping-call-once-and-a-winning-result-of-the-stopping-attempt-is-the-outcome-of-the-call.md)).
   Cancellation is cooperative: the handler sees `ctx.cancelled()`; it may stop (SDK reports `CANCELLED` → record `CANCELLED`, executed UNKNOWN) or ignore it and finish (a late `OK`/declared error is recorded as the final outcome and cached for dedup, [§14.6](14-idempotency-dedup.md)).
4. **In BACKOFF after earlier attempts**: like (2), with `executed` computed per [§12.5](12-outcomes.md) from the earlier attempts.
5. Broadcast: queued/waiting/backoff branches become terminal `CANCELLED` (executed per [§12.5](12-outcomes.md)); running branches become stopping with pending outcome `CANCELLED`; the call-level outcome is decided as `CANCELLED` (`decided_outcome`, with the branch snapshot) (amends L54, [ADR 0039](../adr/0039-cancelled-broadcast-outcome.md)).
6. Streams: [§16.7](16-streaming.md).
7. `reason` (≤ 256 chars) is passed to the responder in `CancelInvocation`, recorded in the call record, the audit log ([§28.4](28-observability.md)) and the call span as an event.
8. Dedup: the record stays `IN_FLIGHT` until the responder stops ([§14.6](14-idempotency-dedup.md)).

## 17.4 Detach and re-attach

- **Detach**: `Detach` frame, or the client closing its `Invoke`/`Attach` stream. For request-response calls only that party stops waiting; nothing changes in the backend; no cancel. For streaming calls a detach or disconnect cancels the call ([§16.7](16-streaming.md)).
- **Attach**: `Gateway.Attach(AttachHeader{call_id})` / HTTP `GET /v1/calls/{call_id}` and `…/events` / `GetCall`. Allowed only for `REQUEST_RESPONSE` calls. Authorization ([ADR 0038](../adr/0038-attach-and-cancel-by-creating-client.md)): a fixed rule (independent of `authz.cancel`): `(caller.client.id != "" && caller.client.id == call.client_id) || (caller.scope != "" && caller.scope == call.scope)`. An `on_behalf_of` token is optional for attach/get/cancel; if supplied it must be valid (else `REJECTED/UNAUTHENTICATED`). SDKs re-attach with the client token only, so expired user tokens never block re-attach of long calls. Control-plane users can view calls via the Admin API instead. The attachment gets its own deadline (`timeout` from the attach header, tightened to the op's policy timeout). It receives: progress frames, then the final outcome when available. If the call is already terminal and its result retained → immediate final; result not retained → `RESULT_EXPIRED`; record gone → `REJECTED/NOT_FOUND`.
- **Transparent SDK re-attach**: if a caller's connection to a node breaks while a request-response call is pending (and the call_id is known from `Accepted`), the SDK reconnects (any node) and attaches with the same call_id and the **remaining** time to its original deadline ([§30.4](30-sdks-codegen.md)). If the connection broke before `Accepted` arrived (a `Moved` before `Accepted` is such a break, as [§6.5](06-deployment-runtime.md) has a draining node send it), the SDK resubmits the call: with an idempotency key (field or auto-generated header key) the resubmission attaches via dedup; without a key, the SDK reports `UNAVAILABLE`-class transport failure to the application (no blind resubmit) [SD].
