# 29. Control plane

All control-plane surfaces are served on the control port, authenticated with Control auth ([§25.4](25-auth.md)), authorized by roles.

## 29.1 Admin API (REST, JSON)

Base path `/api/v1`. Cursor pagination (`?cursor=…&limit=…`, limit ≤ 500, default 50). Errors are problem+json.

| Method & path | Role | Description |
|---|---|---|
| `GET /me` | viewer | identity, roles |
| `GET /contracts` | viewer | contracts with latest revision, ops count, deprecated flags |
| `GET /contracts/{pkg}` | viewer | latest revision details, ops, rendered `.proto` text (regenerated from descriptors) |
| `GET /contracts/{pkg}/revisions` | viewer | revision history (number, hash, pushed_by, at, forced) |
| `GET /contracts/{pkg}/revisions/{n}` | viewer | revision detail |
| `GET /contracts/{pkg}/revisions/{n}/diff?against={m}` | viewer | structural diff + breaking-change report |
| `POST /contracts:check` | viewer + ownership | dry-run ([§9.5](09-registry.md)) |
| `POST /contracts:push` | ownership (`force` requires admin) | push ([§9.5](09-registry.md)) |
| `DELETE /contracts/{pkg}` | admin | delete ([§9.10](09-registry.md)) |
| `GET /ops` | viewer | all ops: pattern, dispatch, delivery, validity, members summary |
| `GET /ops/{op}` | viewer | **effective policy with source layer per field**, validity, expose, live groups/registrations |
| `GET /registrations?op=&group=&node=` | viewer | registrations: group, ops, capacity, credits, labels, SDK, node, lease |
| `DELETE /registrations/{reg_id}` | operator | force-deregister (the owning session learns via `HeartbeatAck` `live=false`) |
| `GET /calls?op=&state=&tenant=&client_id=&since=` | viewer | call summaries |
| `GET /calls/{id}` | viewer | full record: attempts timeline, branches, progress, outcome (no payloads) |
| `GET /calls/{id}/payload?part=request\|result` | admin + op `inspectable` | decrypted payload as JSON; audited (`payload.viewed`) |
| `POST /calls/{id}:cancel` | operator | cancel with reason |
| `POST /calls:cancel` | operator | bulk cancel by filter `{op?, client_id?, tenant?, state?}`; returns count; audited |
| `GET /dedup?op=&scope=&key=` | operator | dedup record (no payload) |
| `GET /clients` | viewer | client registry (ids, labels, methods; never secrets/hashes) |
| `GET /nodes` | viewer | nodes, versions, health, connections, sessions |
| `GET /listeners` | viewer | listeners, labels, auth requirements |
| `GET /config` | admin | effective config, secrets redacted, config hash |
| `GET /audit?action=&since=` | admin | audit events |

### 29.1.1 Answers and queries of the reads built so far `[SD]`

The spec gives no JSON shapes; these are chosen once and kept ([ADR 0366](../adr/0366-admin-api-answers-are-camel-case-lists-are-items-and-next.md)). Members are camelCase; a list is `{"items": [...], "next": "<cursor>"}` with `next` absent on the last page; a time is microseconds since the Unix epoch in a member ending `UnixUs`. A query takes the parameters of its route and `cursor` and `limit` ([ADR 0365](../adr/0365-the-admin-api-pages-with-limit-and-cursor-and-takes-since-as-microseconds.md)): an unknown, repeated or empty parameter and a `limit` outside 1 to 500 are each a 400 problem naming it. A route needs its role and every role above it ([ADR 0363](../adr/0363-every-route-of-the-admin-api-declares-its-role-through-one-gate.md)); a refusal is a 403 and is audited as `control.denied`. A control port that asks no token, as `ostrel dev` has, answers every request as the admin `dev` ([ADR 0364](../adr/0364-a-control-port-that-asks-no-token-admits-a-request-without-one-as-an-admin.md)).

| Route | Answer |
|---|---|
| `GET /me` | `{"subject", "role", "roles"}`, `roles` being every role held, the least privileged first |
| `GET /login` | asks **no token** and is not audited: `{"issuer", "clientId", "scopes"}` of `auth.control.cli`, the issuer being the URL of the control issuer it names; a node with no `auth.control.cli` answers a `404` problem ([ADR 0416](../adr/0416-the-control-port-tells-anyone-the-issuer-and-the-client-id-the-cli-logs-in-with.md)) |
| `GET /audit?action=&since=` | items `{"id", "atUnixUs", "actor": {"surface", "subject", "clientId", "ip"}, "action", "target", "details": {name: text}, "outcome", "traceId"}`, newest first; a node that keeps no audit records in the Backend answers 503 |
| `GET /calls?op=&state=&tenant=&client_id=&since=` | items `{"callId", "op", "state", "tenant", "scope", "clientId", "admittedAtUnixUs", "deadlineUnixUs", "outcome"?}` by call id; `state` is `ADMITTED`, `WAITING`, `QUEUED`, `RUNNING`, `BACKOFF`, `COMPLETED` or `NON_TERMINAL`; an `outcome` is `{"code", "executed"?, "rejectReason"?, "appError"?: {"type", "retryable"}, "detail"?, "detailCode"?, "attempts"}` and never a payload or the text of an error a Responder reported ([ADR 0367](../adr/0367-what-leaves-a-call-is-decided-by-one-allow-list-and-never-holds-a-payload-or-a-token.md)) |
| `GET /calls/{id}` | the record: `{"callId", "op", "contract", "revision", "contentHash", "exchangePattern", "state", "tenant", "scope", "clientId", "userSubject"?, "userIssuer"?, "idempotencyKey"?, "traceparent"?, "callerNode", "stopGraceUs", "pinnedGroup"?, "admittedAtUnixUs", "deadlineUnixUs", "waitUntilUnixUs"?, "expiresAtUnixUs"?, "spanId", "cancel"?, "collect"?, "progress"?: {"percent"?, "atUnixUs"?}, "decided"?, "outcome"?, "branches": [{"branch"?, "state", "currentAttempt", "retries", "redeliveries", "pendingOutcome"?, "outcome"?, "queuedGroup"?, "passedOver"?, "dispatched": [{"attempt", "spanId"}], "attempts": [...]}]}`; the forwarded user token, every payload, the text of an error and of a progress message, the Session and the tracestate and baggage stay out; the cancel's reason and who cancelled and the same reason on the attempt it stops, the idempotency key and the labels of an attempt and of a registration are shown ([ADR 0377](../adr/0377-a-call-detail-names-every-field-it-shows-and-leaves-out-what-a-caller-or-a-responder-wrote.md), [ADR 0397](../adr/0397-a-call-detail-shows-the-cancel-reason-the-idempotency-key-and-the-labels.md)); an unknown or malformed id is a 404 problem |
| `GET /ops` | items `{"op", "contract", "revision", "pattern", "deprecated", "valid", "dispatch"?, "delivery"?, "expose"?, "liveGroups", "liveRegistrations"}` by op id |
| `GET /ops/{op}` | the same, with `"invalidReasons"?`, `"policy"?: {"fields": {<path>: {"value", "source"}}, "groupMaxInFlight": {<group>: {"value", "source"}}}`, one entry in `fields` per Op Policy field, `source` being `builtin`, `cluster`, `service`, `op` or `group_override`, and `"groups": [{"group", "liveRegistrations", "advertisedCredits", "runningAttempts"}]`; the `/` of the op id is percent-encoded ([ADR 0378](../adr/0378-an-op-shows-its-effective-policy-field-by-field-with-the-layer-that-supplied-it.md)); lists the Backend returns whole page by key ([ADR 0379](../adr/0379-a-list-the-backend-returns-whole-is-paged-by-the-key-of-its-entries.md)) |
| `GET /registrations?op=&group=&node=` | items `{"regId", "clientId", "nodeId", "group", "ops", "capacity", "advertisedCredits", "labels", "sdk"?, "leaseTtlUs", "leaseExpiresAtUnixUs"}` by registration id; `sdk` is `<name>/<version>` as the Session declared it, absent when it declared none; the Session id is never shown ([ADR 0383](../adr/0383-a-registration-carries-the-sdk-its-session-declared-and-a-listing-filters-by-node.md)) |
| `GET /nodes` | items `{"nodeId", "version", "startedAtUnixUs"}` by node id: the nodes the Backend lists. A node's health, connections and sessions are not shown, because the Backend holds none of them and the node keeps no counts of them; they come with the metrics |
| `GET /listeners` | items `{"name", "kind", "bind", "expose", "requireClientAuth", "acceptUserAuth", "tls"}` by name, from the config the node started on; `expose` is the Listener's labels and `tls` only whether it has TLS, never the path of a certificate or key |
| `GET /clients` | items `{"clientId", "enabled", "labels", "methods"}` by client id; `methods` are names only, `client_secret` and `federation:<entry>`. Never a secret hash, a key or a URL of a method ([ADR 0384](../adr/0384-the-admin-apis-small-reads-show-no-more-than-they-need.md)). A node with no client registry lists none |
| `GET /dedup?op=&scope=&key=` | operator; the three parameters are required (a missing or empty one is 400) and `cursor` and `limit` are refused; the record `{"callId", "state", "cached"?, "admittedAtUnixUs", "expiresAtUnixUs"?}`, `state` being `IN_FLIGHT` or `COMPLETED`, `cached` present once completed and `expiresAtUnixUs` once the record has an expiry; never the request hash, a payload or a result; no record is 404 |
| `GET /contracts` | items `{"package", "revision", "contentHash", "pushedBy", "pushedAtUnixUs", "forced", "opCount", "deprecatedOpCount"}` by package: the latest revision of each contract the node holds ([ADR 0385](../adr/0385-the-admin-api-reads-contracts-from-the-latest-revisions-and-their-history-from-the-backend.md)) |
| `GET /contracts/{pkg}` | the same, with `"ops": [{"op", "pattern", "deprecated", "valid"}]` in declaration order, `valid` being the op's validity under the node's config; an unknown package is a 404. The rendered `.proto` text is not yet shown ([ADR 0388](../adr/0388-the-proto-text-of-a-revision-is-left-out-until-a-renderer-is-chosen.md)) |
| `GET /contracts/{pkg}/revisions` | items `{"revision", "contentHash", "pushedBy", "pushedAtUnixUs", "forced"}`, oldest first, the cursor being the number padded to ten digits; a package with no revision is a 404 |
| `GET /contracts/{pkg}/revisions/{n}` | the detail of the contract of `GET /contracts/{pkg}`, for revision `n`; a revision never pushed, removed by retention or that does not load is a 404 |
| `GET /contracts/{pkg}/revisions/{n}/diff?against={m}` | `{"package", "revision": n, "against": m, "compatible", "breaking": [{"rule", "path", "detail"}], "structural": [{"element", "name", "change", "detail"?}]}`; `against` is required, `cursor` and `limit` are refused, `n == m` is allowed and empty. `breaking` is what a push of `n` over `m` would be checked for if every op of `m` were in use, so an op `n` deletes is `RPC_DELETED` and `compatible` says that a push would pass even then; `structural` lists messages, fields, enums, enum values, services, ops and options (`element`) that were `added`, `removed` or `changed` (`change`) from `m` to `n`, sorted by element (in the order messages, fields, enums, enum values, services, ops, options), then by name, then by change ([ADR 0386](../adr/0386-the-structural-diff-of-two-revisions-is-a-pure-function-of-their-descriptor-pools.md), [ADR 0387](../adr/0387-the-diff-route-runs-the-breaking-change-rules-from-the-revision-it-is-against-to-the-revision-of-its-path.md), [ADR 0398](../adr/0398-the-diff-treats-every-op-of-the-revision-it-is-against-as-in-use.md)) |
| `POST /calls/{id}:cancel` | operator; body `{"reason"}` (at most 256 characters, nothing else); the call's status as the cancel leaves it, `{"callId", "state": "COMPLETED", "outcome"}` for a finished call, which a replay answers too, or `{"callId", "state": "RUNNING", "cancelRequested": true}` while an attempt stops, each with `"made"`, false when the call was finished or already stopping and the record then carries `effect=none` ([ADR 0403](../adr/0403-a-write-that-changed-nothing-is-recorded-as-having-had-no-effect.md)); no op rule, Listener or scope judges it and `by` is `control:` and the operator's subject, a prefix no Client id of the registry may begin with ([ADR 0406](../adr/0406-an-operators-cancel-names-the-control-subject-with-a-prefix-a-client-id-may-not-have.md)); an unknown or malformed id is a 404; audited `call.cancelled` whether allowed or refused ([ADR 0389](../adr/0389-an-operators-cancel-is-a-use-case-of-its-own-that-no-call-rule-judges.md)) A write the Backend may have applied is a 503 of type `urn:ostrel:control:unconfirmed` saying so, audited with the outcome `unconfirmed` and never `denied` ([ADR 0402](../adr/0402-a-write-the-backend-may-have-applied-is-unconfirmed-and-never-denied.md)). |
| `POST /calls:cancel` | operator; body `{"op"?, "client_id"?, "tenant"?, "state"?, "reason"}`, at least one filter member, `state` also `NON_TERMINAL`, the calls in progress when no state is named; `{"cancelled": n, "more"}`, the calls this bulk cancelled and not the ones it looked at, at most 1,000 per request and at most 10,000 calls looked at, `more` being true when it stopped at either bound with calls of the listing left (the operator repeats the request); the record names `filter`, `count` and `more` ([ADR 0404](../adr/0404-a-bulk-cancel-is-bounded-by-a-cap-and-its-record-says-how-far-it-got.md), [ADR 0425](../adr/0425-a-bulk-cancel-is-bounded-in-the-calls-it-looks-at-as-well-as-in-the-cancels-it-makes.md)); calls admitted while it runs are not cancelled; a body not sent as `application/json` is a 415 and one over 64 KiB a 413 ([ADR 0405](../adr/0405-a-write-body-over-the-limit-is-413-a-body-not-sent-as-json-is-415-and-the-in-use-refusal-is-a-problem.md)); a Backend failure stops it with that failure's problem plus `cancelled` and `partial`; audited once as `call.bulk_cancelled` ([ADR 0390](../adr/0390-a-bulk-cancel-names-what-it-cancels-counts-what-it-cancelled-and-stops-at-the-first-failure.md)) A write the Backend may have applied is a 503 of type `urn:ostrel:control:unconfirmed` saying so, audited with the outcome `unconfirmed` and never `denied` ([ADR 0402](../adr/0402-a-write-the-backend-may-have-applied-is-unconfirmed-and-never-denied.md)). |
| `DELETE /registrations/{reg_id}` | operator; the registration is found in the live listing first, so an unknown or malformed id, and a registration whose lease ran out, is a 404; `{"regId", "clientId", "group", "ops"}` of what was removed; the Session learns at its next heartbeat and may register again, the removal barring nothing; no new claim is made under the removed registration, and an attempt already running continues under its own lease and its result is accepted ([ADR 0407](../adr/0407-a-forced-removal-leaves-the-attempts-in-flight-to-their-leases-and-makes-no-new-claim.md)); audited `registration.force_removed` ([ADR 0391](../adr/0391-a-forced-removal-is-found-in-the-live-listing-answers-what-it-removed-and-bars-nothing.md)) A write the Backend may have applied is a 503 of type `urn:ostrel:control:unconfirmed` saying so, audited with the outcome `unconfirmed` and never `denied` ([ADR 0402](../adr/0402-a-write-the-backend-may-have-applied-is-unconfirmed-and-never-denied.md)). |
| `DELETE /contracts/{pkg}` | admin; `{"package", "revision"}`, the last revision the contract had (a contract another node deleted first is answered the same and recorded with `effect=none`, [ADR 0403](../adr/0403-a-write-that-changed-nothing-is-recorded-as-having-had-no-effect.md)); refused 409, as `application/problem+json`, naming the `ops` (and in `detail`) while any op of the contract has a live registration or a call that is not terminal, 409 when another node changed the contracts twice meanwhile; an unknown or malformed package is a 404; audited `contract.deleted` whether allowed or refused ([ADR 0392](../adr/0392-deleting-a-contract-is-refused-while-an-op-of-it-is-in-use-and-names-the-ops.md)) A write the Backend may have applied is a 503 of type `urn:ostrel:control:unconfirmed` saying so, audited with the outcome `unconfirmed` and never `denied` ([ADR 0402](../adr/0402-a-write-the-backend-may-have-applied-is-unconfirmed-and-never-denied.md)). |
| `GET /config` | the canonical effective config and its hash: `{"config": {...}, "hash": "sha256:<hex>"}`. `config` is the JSON of the config with every default applied, the config file's own key names (snake_case, not camelCase), object keys sorted and no whitespace, each secret as the `foo_env` or `foo_file` key that references it and never its value, written exactly as the hash is of ([ADR 0382](../adr/0382-get-config-is-an-admin-read-that-serves-the-canonical-document-the-hash-is-of.md)) |

## 29.2 UI

- Server-rendered with `askama` templates and `htmx` (embedded asset), served at `/ui/` on the control port. No SPA, no external assets, no Node build step. Live views refresh via htmx polling (2 s) [SD].
- Pages: **Overview** (nodes, live counts), **Contracts** (list, revision history, `.proto` view, diff, check form with descriptor upload), **Ops** (effective policy with per-field source badges `builtin/cluster/service/op/group_override`, validity, expose, members), **Registrations** (groups, leases, credits, instance labels, SDK versions), **Calls** (filters, detail with attempt timeline, progress, cancel button for operators), **Dedup lookup**, **Clients**, **Nodes**, **Config** (read-only; changes happen via ConfigMap + restart), **Audit**.
- Payload viewing only for admins on `inspectable` ops, with explicit "reveal" action (audited).
- Accessibility: semantic HTML, keyboard navigable [SD].

## 29.3 Roles

| Capability | viewer | operator | admin |
|---|---|---|---|
| read contracts, ops, registrations, calls, nodes, clients, listeners | ✓ | ✓ | ✓ |
| check contracts (subject to ownership) | ✓ | ✓ | ✓ |
| push contracts | ownership rule | ownership rule | ✓ (any prefix, `force`) |
| cancel calls, bulk cancel, force-deregister, dedup lookup | | ✓ | ✓ |
| delete contracts, view config, audit, payloads (inspectable ops) | | | ✓ |

## 29.4 CLI (`ostrel ctl`)

`--server` (or `OSTREL_CONTROL_URL`), `--output table|json|yaml`, token from `ostrel ctl login` cache or `OSTREL_TOKEN`.

```
ostrel ctl login | logout | whoami
ostrel ctl contracts list | get <pkg> | revisions <pkg> | diff <pkg> <n> <m> | delete <pkg>
ostrel ctl ops list | get <op>
ostrel ctl registrations list [--op] [--group] | deregister <reg_id>
ostrel ctl calls list [--op] [--state] [--tenant] | get <call_id> | cancel <call_id> --reason … | cancel-bulk --op … --reason …
ostrel ctl dedup get --op … --scope … --key …
ostrel ctl nodes list
ostrel ctl config get
ostrel ctl audit list [--since 1h]
ostrel contract check|push …        # top-level (CI-friendly), uses the same API
```

### 29.4.1 What the commands print and leave with `[SD]`

Decided once and kept ([ADR 0414](../adr/0414-the-contract-subcommands-take-the-specs-names-and-share-one-control-client-and-one-token-source.md), [ADR 0415](../adr/0415-ostrel-ctl-prints-an-answer-in-three-outputs-and-leaves-with-a-code-of-its-own-for-an-unconfirmed-write.md)).

- `--server` is a global flag of the binary, and so is `--insecure-http`; a subcommand that opens no control connection ignores both; `OSTREL_CONTROL_URL` names the control plane when `--server` is absent. The token is read from `OSTREL_TOKEN`, never from a flag, and is never printed. `ostrel contract check|push` take the same `--server` and `OSTREL_TOKEN`, `-I <dir>` for the include paths of `.proto` sources and `--descriptor-set <file>` for a prebuilt set.
- The token goes only over `https://` or to this machine; plain `http://` to another machine is refused before any request unless `--insecure-http` is given, and no redirect is followed ([ADR 0424](../adr/0424-the-token-goes-only-over-https-or-to-this-machine-and-the-cli-follows-no-redirect.md)). Text the control plane or the issuer sent is printed with its control characters written out ([ADR 0423](../adr/0423-nothing-the-control-plane-or-the-issuer-sent-reaches-the-terminal-as-a-control-sequence.md)).
- A `list` follows the cursors to the last page and prints the items of every page as one array, and stops with an error at a cursor the control plane gave twice running or after 10,000 pages; a name of `.` or `..` is refused before any request ([ADR 0429](../adr/0429-a-list-stops-at-a-repeated-cursor-and-at-a-bound-of-pages-a-dot-name-is-refused-and-the-flags-stay-global.md)); `--limit n` (1 to 500) asks one page of `n` instead. `--output json` is the answer pretty-printed, `--output yaml` the same document in block YAML, `--output table` plain columns, a time in RFC 3339 UTC and a duration in the unit suffixes of the config; `config get` prints the document as it was served.
- `calls list` takes `--op`, `--state` (`ADMITTED`, `WAITING`, `QUEUED`, `RUNNING`, `BACKOFF`, `COMPLETED` or `NON_TERMINAL`, in either case) and `--tenant`; `calls cancel <call_id> --reason …` and `calls cancel-bulk --reason …` take a reason of at most 256 characters; `cancel-bulk` takes `--op`, `--client-id`, `--tenant` and `--state`, at least one of them (the CLI refuses it before any request), and asks once, saying when calls remain, unless given `--all`, which asks again until none is left and stops with an error at the second request running that cancelled none while saying calls remain; `audit list --since 1h` takes the duration grammar of the config and asks for the events of that long ago or less.
- `login` reads the issuer and the client id from `GET /api/v1/login`, runs the device authorization grant, prints the verification URI and the user code to the error stream and `logged in to <server>` to the output stream, and caches the login; `logout` forgets the login to the server without a request and succeeds when there is none; `whoami` prints `GET /me` with a member `tokenSource` of `environment` or `cache` ([ADR 0417](../adr/0417-ostrel-ctl-login-is-the-device-authorization-grant-against-an-issuer-that-is-https-or-this-machine.md) to [0421](../adr/0421-no-token-and-no-device-code-leaves-the-cli-in-output-an-error-or-a-log.md)). The token a command presents is `OSTREL_TOKEN`, else the cached login, which is refreshed once when it has expired and holds a refresh token.
- Exit codes: 0 for an answer; 1 for a refusal or a failure, printed on the error stream as `<title> (<status>): <detail>`; 2 for a command line that cannot be read; 3 for a write the Backend may have applied (a 503 of type `urn:ostrel:control:unconfirmed`), which is not to be repeated before the state is read.

## 29.5 MCP endpoint

- Transport: MCP Streamable HTTP at `/mcp` on the control port; auth per [§25.4](25-auth.md).
- Read-only tools (default): `list_contracts`, `get_contract`, `diff_revisions`, `check_contract`, `list_ops`, `get_op_policy`, `list_registrations`, `list_calls`, `get_call`, `get_dedup_record`, `list_nodes`, `get_config` (admin), `list_audit` (admin).
- Write tools only if `control.mcp.allow_writes: true` and caller has `operator`: `cancel_call`. Contract push and payload viewing are never exposed via MCP [SD].
- Tool results are JSON; descriptions explain fields so agents can use them.
