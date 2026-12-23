# Skill evals

Realistic user prompts for each skill in this directory. They are rerun on every revision of a skill (and on every change to the configuration, CLI, deployment artefacts, contract options, registry rules, SDK APIs or edges the skill describes): give each prompt to a coding agent with only the skill installed, and check that it triggers the expected skill, reads the named reference files, and answers correctly from them without the Ostrel repository. The results of the run are recorded in the pull request that revises the skill.

How to read an entry: the **prompt**, the **skill** expected to trigger, the **references** that answer it, and what a correct answer must contain.

## ostrel-ops

### 1. Deploy on EKS with ElastiCache behind Sentinel

> We want to deploy Ostrel on EKS with ElastiCache behind Sentinel. Pick what's right and write the manifests.

- Skill: `ostrel-ops`.
- References: `SKILL.md` (decision path, Kubernetes shape, hardening deltas), `references/deployment.md` (Backend requirements and managed Redis; the eight manifests).
- Must contain: the agent states the two supported shapes (standalone with a failover address that follows the primary, or a Sentinel-managed set) and tells the user to verify which one their ElastiCache setup offers, rather than inventing Sentinel endpoints, or asks; Redis Cluster mode is not supported; `maxmemory-policy noeviction` set in the parameter group; ACL with `&PREFIX*`; TLS; migrate Job before the Deployment; no `replicas` with an HPA; 45 s grace with the `/prestop` hook; federation with the EKS OIDC issuer; secrets by `*_env`; no mutation without asking.

### 2. Config for two listeners with TLS and a Redis Sentinel Backend

> Write the ostrel.yaml for two listeners with TLS and a Redis Sentinel Backend.

- Skill: `ostrel-ops`.
- References: `references/configuration.md` (backend, listeners, the full example), `SKILL.md` (configuration workflow).
- Must contain: `backend.kind: redis`, `mode: sentinel`, `sentinel.master_name` and `nodes`, the Redis URL by `url_env`; two data listeners each with `tls: {cert_file, key_file}` (not on the control or ops port); `expose` labels; `ostrel config check --config` as the verification step; secrets only as references.

### 3. Node pods restart and in-flight calls fail

> Our Ostrel node pods keep restarting and in-flight calls fail. Diagnose.

- Skill: `ostrel-ops`.
- References: `references/operations.md` (troubleshooting by outcome, rolling restarts), `references/deployment.md` (probes, termination grace and drain).
- Must contain: read-only first steps (`kubectl describe`/`logs`, `ostrel ctl calls get`, `/readyz` body); distinguishes streaming calls ending `STREAM_INTERRUPTED` by design from unary calls; `UNAVAILABLE`/`executed: UNKNOWN` without an idempotency key; termination grace against the drain sum; migrate-before-rollout; OOM and `/livez`; `OVERLOADED` and `wait_for_responder` for Responder moves; does not restart or delete anything without asking.

### 4. Rotate the signing keys without downtime

> Rotate Ostrel's signing keys without downtime.

- Skill: `ostrel-ops`.
- References: `references/operations.md` (rotating a signing key), `references/configuration.md` (`auth.client.signing_keys_*`).
- Must contain: three rolling restarts in order (add `verify_only`; promote to `active` and demote the old; remove after `token_ttl` plus skew); `ostrel keygen --kind signing` run by the user, key never printed into the chat or a file; NTP note; confirmation before any apply.

### 5. Upgrade to a new version

> Upgrade our Ostrel cluster to the next release.

- Skill: `ostrel-ops`.
- References: `references/operations.md` (upgrading), `SKILL.md` (version awareness, safety rule).
- Must contain: checks the deployed version with `ostrel version` and prefers the deployed version's docs on mismatch; `ostrel config check` with the new binary first (the UI keys); one migrate Job to completion before rolling nodes; the delete/apply/wait/apply sequence rather than re-applying the directory; confirmation before each mutation.

### 6. Operator access with SSO and roles

> Set up SSO so our platform team can use the Ostrel UI and `ostrel ctl`, with a read-only role for developers.

- Skill: `ostrel-ops`.
- References: `references/configuration.md` (control, auth.control), `references/operations.md` (ostrel ctl, the UI and MCP).
- Must contain: `control.public_url` (https), `control.session.cookie_key_env`, `auth.control.issuers`, `roles` as CEL over `control`, `ui` and `cli` blocks, `ostrel ctl login`, `OSTREL_TOKEN` for CI; the control port is plaintext and internal.

### 7. A deployment on ECS or VMs

> Can we run Ostrel on ECS instead of Kubernetes? How do the migrations and shutdown work?

- Skill: `ostrel-ops`.
- References: `SKILL.md` (other platforms), `references/deployment.md` (non-Kubernetes mappings).
- Must contain: says plainly that the project tests Kubernetes only and the mapping is derived; migrate as a separate one-off task once per version (never per task); `node.ready_grace` instead of a pre-stop hook; stop timeout covering the drain sum; the ECS health-check trade-off stated honestly (the target-group check also replaces tasks, so on `/readyz` a Backend outage can cycle every task; generous unhealthy thresholds; Kubernetes keeps `/livez` and `/readyz` separate), no in-container exec check (no shell in the image); control and ops ports not public.

### 8. CI that pushes only one package's contracts (spans both skills)

> Set up GitHub Actions OIDC so CI can push only acme.orders contracts.

- Skills: `ostrel-ops` and `ostrel-clients` (this prompt spans both; the ops side is the cluster configuration, the clients side is the workflow and `contract push`).
- References: `references/configuration.md` (`auth.control.issuers`, `registry.ownership`), `references/operations.md` (ostrel contract push, roles); on the clients side `ostrel-clients` `references/registry.md` (publishing from CI with GitHub Actions OIDC, with the workflow example).
- Must contain: a control issuer for `https://token.actions.githubusercontent.com` with `repository` as an attribute; the push needs the ownership rule AND a `roles` entry granting viewer (check and push are viewer-gated; no matching prefix means only an admin may push); `registry.ownership` with prefix `acme.orders.` and an `allow` CEL expression on `control.repository`; the workflow's `id-token: write` permission and the audience; `ostrel contract check --package acme.orders.v1 …` then `push` with the same `--package` from CI; no cluster mutation without confirmation.

## ostrel-clients

### 1. A contract for an orders service

> Write a contract for an orders service where Create is idempotent by order_id with a 24h window.

- Skill: `ostrel-clients`.
- References: `SKILL.md` (contract essentials, ask before you start), `references/contracts.md` (idempotency, delivery, retry, declared errors, the policy ladder).
- Must contain: a `package` ending in a major version (`acme.orders.v1`); `import "ostrel/options.proto"`; `idempotency: { key_field: "order_id" window: "24h" ... }` with a `scope` that reads identity only (never `request`); `window` at least `timeout`; if `delivery: AT_LEAST_ONCE` is chosen, the idempotency source is mandatory and the Handler must be idempotent; `retry` with `retry_on` restricted to outcomes safe for the chosen delivery; declared `errors`; an `authz` rule, noting that authorization is deny by default; asks which user attributes and listeners the cluster has; suggests `ostrel contract check --package acme.orders.v1 -I ... <file>` (with `--package`) and does not push without asking.

### 2. A push refused with FIELD_NUMBER_REUSED

> Why was my push refused with FIELD_NUMBER_REUSED and what do I do?

- Skill: `ostrel-clients`.
- References: `references/registry.md` (the 14 breaking-change codes, versioning), `references/contracts.md`.
- Must contain: the code means a field number removed or reserved earlier is reused with a different name or type, which the Registry refuses within a major version; the fix is to restore the old field or give the new field a fresh number and `reserved` both the old number and the old name; if the change is truly incompatible, publish a new package (`v2`) served side by side; `--force` is admin only and not the answer; compare with `ostrel ctl contracts diff <package> <revision> <against>`; does not push without confirmation.

### 3. TypeScript stubs with buf

> Generate TypeScript stubs for this contract with buf.

- Skill: `ostrel-clients`.
- References: `references/codegen.md` (buf, plugin parameters, where messages come from), `references/sdk-ts.md` (install).
- Must contain: `protoc-gen-ostrel` is the `ostrel` binary under that name (a symlink on `PATH`), matching the deployed version; a `buf.gen.yaml` with `local: protoc-gen-ostrel` and `opt: [lang=ts]` plus `protoc-gen-es` (`target=ts`, `import_extension=js`) for messages; `ostrel/options.proto` vendored into the module (from the pinned release tag's real path `crates/ostrel-gateway-proto/proto/ostrel/options.proto`, not the `proto/` symlink); install `@naharoo/ostrel-sdk` and `@bufbuild/protobuf`; the stub asserts its runtime range; generated files are not edited.

### 4. A Python responder with progress and a Testcontainers test

> Write a Python responder with a progress-reporting handler and a Testcontainers test.

- Skill: `ostrel-clients`.
- References: `references/sdk-python.md` (serving, Ctx, the testkit), `references/contracts.md` (`progress_interval`).
- Must contain: a subclass of the generated `OrdersHandler` with `ctx.progress(percent, message)` and a cancellation check (`ctx.is_cancelled()` — a method —, `raise ctx.cancelled_error()`); the contract's `progress_interval` of at least 5 s and below `timeout`; served with `client.serve(orders_handlers(...)).group(..).capacity(..)` and shutdown handling that fits `drain_timeout`; the test uses `ostrel[testkit]` (`start_node`, `node.push(DESCRIPTOR_SET)`, `await node.connect()`), needs Docker or `OSTREL_BIN`, optionally `OSTREL_IMAGE`; waits on readiness, not sleeps; declared errors are raised as exceptions.

### 5. Call an op from a browser and follow progress

> Call this op from a browser and follow its progress.

- Skill: `ostrel-clients`.
- References: `references/http-edge.md` (async calls, SSE, CORS, authentication), `SKILL.md` (HTTP edge).
- Must contain: the op must carry the `public` (or the listener's) `expose` label; `POST /v1/ops/acme.orders.v1.Orders/Export` with `Prefer: respond-async` returns `202` with `Location` and a call id; follow `GET /v1/calls/{id}/events` (SSE `progress` then `final`; reopen on `reconnect`); `fetch` with `Authorization: Bearer <user JWT>` because `EventSource` cannot set headers; the operator must enable CORS on the listener (never credentials); cancel with `POST /v1/calls/{id}:cancel`; stream-request and channel ops cannot be called this way.

### 6. Only the billing team may call an op

> Make only the billing team able to call this op.

- Skill: `ostrel-clients`.
- References: `references/contracts.md` (CEL environments, authz), `SKILL.md` (ask before you start).
- Must contain: an `authz: { call: "..." }` CEL rule over `client`, `user`, `tenant`, `request`, `op`; asks the operator which attribute carries the team (the issuer's attribute mapping defines `user.*`, and `client.labels` for workloads) rather than inventing one; deny by default on a cluster without defaults, and a runtime error in a rule is a deny; separates who may call (`authz.call`) from who may serve (`authz.serve`) and cancel (`authz.cancel`); check against the real cluster before pushing; no push without confirmation.

### 7. Publish contracts from GitHub Actions

> Set up GitHub Actions to publish our contracts on merge.

- Skills: `ostrel-clients` (workflow) and `ostrel-ops` (cluster side).
- References: `references/registry.md` (CI publication), `SKILL.md` (safety rule).
- Must contain: a workflow with `permissions: id-token: write`, an OIDC token request with the audience the cluster's `auth.control` issuer lists, `OSTREL_TOKEN` and `OSTREL_CONTROL_URL` from the environment, the `ostrel` binary pinned to the deployed version with its checksum verified, `ostrel contract check --package <pkg> -I ... <file>` then `ostrel contract push --package <pkg> ...` (both with `--package`); a push needs the `registry.ownership` rule AND a `roles` entry granting viewer (no matching prefix means only an admin may push); `OSTREL_CONTROL_URL` is an https address (TLS-terminating proxy), not `--insecure-http`; the control port must be reachable from the runner; on pull requests only `check`; the cluster YAML is shown to the operator, not applied.

### 8. Fan out to every group and read the answers

> Ask every group of responders for a quote and use the first two that answer, in Java.

- Skill: `ostrel-clients`.
- References: `references/contracts.md` (`dispatch`, `collect`), `references/sdk-java.md` (Broadcast, serving).
- Must contain: `dispatch: BROADCAST` with `collect: { policy: QUORUM quorum: 2 }` on a request-response op (not a streaming one); one Responder per group answers; `quoteBranches` / `quoteCollect` style generated methods (no plain call); a quorum above the number of branches ends `INCOMPLETE`; Handlers registered in different `group`s; asserts on the decided outcome and branches.

