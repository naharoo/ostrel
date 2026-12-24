# The Registry: check, push, rules, breaking changes, CI publication

Contracts live in Ostrel's built-in Registry. `ostrel contract check` is a dry run; `ostrel contract push` writes a new immutable **revision**. For the normative text fetch `docs/spec/09-registry.md` and `docs/spec/29-control-plane.md` from github.com/naharoo/ostrel at the tag matching the deployed version (see the pinned tag note in `SKILL.md`).

**Safety:** `check` is read-only against the cluster; `push` mutates a shared Registry that every node and every Caller and Responder sees at once. Run `check` freely; confirm with the user before any `push` to a shared cluster, and never use `--force` without an explicit instruction from an admin.

## Contents

- [The commands](#the-commands)
- [What a push carries](#what-a-push-carries)
- [The pipeline](#the-pipeline)
- [Semantic rule codes](#semantic-rule-codes)
- [The 14 breaking-change codes](#the-14-breaking-change-codes)
- [Versioning and lifecycle](#versioning-and-lifecycle)
- [Responder compatibility at registration](#responder-compatibility-at-registration)
- [Revisions, pinning and diffs](#revisions-pinning-and-diffs)
- [Publishing from CI with GitHub Actions OIDC](#publishing-from-ci-with-github-actions-oidc)

## The commands

```sh
# Dry run against a cluster (reads; writes nothing)
ostrel contract check --package acme.orders.v1 -I proto -I vendor proto/acme/orders/v1/orders.proto

# Local-only check: against the cluster config file, no cluster, no breaking-change check
ostrel contract check --offline --config ostrel.yaml --package acme.orders.v1 -I proto -I vendor proto/acme/orders/v1/orders.proto

# From a prebuilt descriptor set (for example `buf build -o orders.binpb`)
ostrel contract check --package acme.orders.v1 --descriptor-set orders.binpb

# Write a new revision (MUTATION: confirm first)
ostrel contract push  --package acme.orders.v1 -I proto -I vendor proto/acme/orders/v1/orders.proto
```

| Flag | Meaning |
|---|---|
| `--package <pkg>` | **required**: the contract package the files declare |
| `<files...>` | `.proto` sources (compiled in-process by a pure-Rust compiler) or encoded `FileDescriptorSet` files; required unless `--descriptor-set` |
| `-I <dir>` | directory the imports of the `.proto` sources resolve against (repeat); `ostrel/options.proto` must be reachable through one |
| `--descriptor-set <file>` | a prebuilt, encoded `FileDescriptorSet` that includes imports |
| `--offline` | check against the config alone (`--config`, default `/etc/ostrel/ostrel.yaml`); every step except the breaking-change check; needs no cluster; ownership is not applied |
| `--force` (push only) | override a breaking-change refusal; admin only, never for an op in use |
| `--server <url>` | base URL of the cluster's **control port** (global flag; else `OSTREL_CONTROL_URL`) |
| `--insecure-http` | allow a token to travel over plain `http://` to a host that is not this machine (global; avoid) |
| env `OSTREL_TOKEN` | the bearer token for the control plane; read from the environment, never from a flag. Both `check` and `push` against a cluster refuse to run without it (`--offline` needs none) |

Without `--server`/`OSTREL_CONTROL_URL` and without `--offline`, the command refuses ("a contract is checked against a cluster with --server or OSTREL_CONTROL_URL, or against the config alone with --offline"). The control port (7790 by default) exists only on a node whose config has an `auth.control` section (an `ostrel dev` node serves it on loopback without login); a cluster without it has no Admin API, so no `check` against the cluster and no `push` (use `--offline`, and ask the operator). The port is internal in a typical deployment: reaching it from a laptop or CI needs network access the operator provides. The token in `OSTREL_TOKEN` is the user's credential: never print it, write it to a file, or paste it into a message; let the user export it, or use the CI flow below. A person logs in once with `ostrel ctl --server <url> login` (credentials are cached for `ostrel ctl`; for CI use `OSTREL_TOKEN`).

Admin API behind the commands (JSON, control port, base path `/api/v1`): `POST /contracts:check` (the ownership rule decides; no role needed), `POST /contracts:push` (the ownership rule decides; no role needed; `force` needs admin), both with body `{package, descriptor_set (base64), force?}`; `GET /contracts`, `GET /contracts/{pkg}`, `GET /contracts/{pkg}/revisions`, `GET /contracts/{pkg}/revisions/{n}/diff?against={m}`, `DELETE /contracts/{pkg}` (admin; refused while the contract has live registrations or non-terminal calls). The answer is `{ok, revision?, content_hash, errors: [{path, code, message}], warnings, diff_summary}`; error paths name descriptor elements, for example `acme.orders.v1.Orders/Create#ostrel.op.retry.retry_on`, and the CLI maps them back to file and line. The same request twice is a no-op returning the existing revision.

## What a push carries

One contract is one protobuf package. A push carries a descriptor set with every file of that package **and its full transitive dependency closure** (`ostrel/options.proto`, `google/protobuf/*.proto`, shared packages). `ostrel contract` builds it from the sources and `-I` paths; with `buf`, `buf build -o orders.binpb` produces one. Only files of the pushed package may declare services that become ops. The content hash is `sha256:` over a canonical form (source info removed, `json_name` filled, files sorted, deterministic encoding); codegen embeds the same canonical set and hash so they compare equal.

## The pipeline

Both `check` and `push` run these steps in order and stop at the first failure; `check` stops before writing:

1. **Parse**: the set decodes.
2. **Ownership**: the caller's control principal satisfies the `allow` CEL of the longest matching `registry.ownership` prefix; no matching prefix means only an `admin` may push. A caller it refuses never reaches the link.
3. **Link**: all imports present, the package exists.
4. **Naming**: package version segment; group names match `^[a-z0-9][a-z0-9._-]{0,62}$`; quota names unique per op.
5. **Options**: every `(ostrel.op)` and `(ostrel.service_defaults)` parses; no unknown fields inside.
6. **Effective policy** resolved against the cluster's current config, then the **semantic rules** below.
7. **CEL**: every expression compiles and type-checks, including request-field references.
8. **Caps**: values within the cluster's `caps`.
9. **Servability**: for every op and every label in its effective `expose`, some listener serving the label supports the op's pattern and dispatch (the HTTP edge does not support STREAM_REQUEST or CHANNEL).
10. **Breaking-change check** against the latest revision (skipped for the first revision). Override: `force` by an admin, audited.
11. **Write** (push only), with optimistic concurrency; on a conflict it re-runs from step 10 once, then fails `409`.

Because step 6 reads the cluster's current config, **a contract valid on one cluster can fail on another**: check against the cluster you will push to (or `--offline` with that cluster's config file).

## Semantic rule codes

Stable, never renamed or reused. Errors unless marked warning.

| Code | Rule |
|---|---|
| `ALO_REQUIRES_UNARY` | AT_LEAST_ONCE needs a REQUEST_RESPONSE op |
| `ALO_REQUIRES_IDEMPOTENCY` | AT_LEAST_ONCE needs an `idempotency` source |
| `IDEMPOTENCY_REQUIRES_UNARY` | `idempotency` needs REQUEST_RESPONSE |
| `IDEMPOTENCY_FIELD` | `key_field` must resolve through singular message fields to a singular `string`, `bytes` or integer field |
| `DEDUP_WINDOW_LT_TIMEOUT` | `idempotency.window` must be at least `timeout` |
| `SCOPE_IDENTITY_ONLY` | `idempotency.scope` may use `client`, `user`, `tenant`, `op`, never `request` |
| `BROADCAST_REQUIRES_UNARY` | BROADCAST needs REQUEST_RESPONSE |
| `GROUP_SELECTION_UNICAST_ONLY` | a non-default `group_selection` needs UNICAST |
| `PREFERRED_NEEDS_GROUPS` | PREFERRED needs a non-empty `preferred` list |
| `TARGET_ONLY_TARGETED` | `group_selection.target` needs mode TARGETED |
| `INSTANCE_PREFERENCE_UNICAST_ONLY` | an op that sets `prefer_instance_labels` itself must be UNICAST |
| `INSTANCE_PREFERENCE_WAIT` | `prefer_instance_wait` above zero and at most 1 m |
| `COLLECT_BROADCAST_ONLY` | a non-`ALL` collect policy needs BROADCAST |
| `QUORUM_VALUE` | QUORUM needs `quorum >= 1` |
| `RETRY_SAFETY` | AT_MOST_ONCE: `retry_on` within `{NO_RESPONDERS, THROTTLED, OVERLOADED, APP_ERROR_RETRYABLE, UNAVAILABLE}` |
| `RETRY_STREAMS` | streaming ops need `max_attempts == 1` |
| `RETRY_VALUES` | `max_attempts >= 1`, `backoff.initial > 0`, `multiplier >= 1.0`, `max >= initial` |
| `ATTEMPT_TIMEOUT` | `attempt_timeout <= timeout` |
| `WAIT_LT_TIMEOUT` | `wait_for_responder < timeout` |
| `PROGRESS_INTERVAL` | `progress_interval >= 5s` and `< timeout` |
| `STREAM_ALO` | streaming ops are AT_MOST_ONCE |
| `STREAM_WINDOW_ITEMS` | streaming needs `window_items >= 1` |
| `STREAM_WINDOW_BYTES` | streaming needs `window_bytes >= max_item_bytes` and `>= 1` |
| `ERRORS_RESOLVE` | each `errors` entry resolves to a message type; no duplicates |
| `QUOTA_DEFINITION` | RATE: `rate_per_second > 0` (at most one call per microsecond), `burst >= 1`; CONCURRENCY: `max_in_flight >= 1`; names unique in the op |
| `OP_NAMES_TOO_LONG` | the full names of the op, its request, response and declared errors total at most 2048 bytes |
| `ENCRYPTION_WITHOUT_PROVIDER` | `encrypt_payloads` needs a cluster payload-encryption provider; otherwise the op is INVALID |
| `NOT_SERVABLE` | an `expose` label no suitable listener serves |
| warning `STREAM_OPTIONS_STREAMING_ONLY` | `stream` options on a unary op are ignored |
| warning `REDELIVERIES_ALO_ONLY` | `max_redeliveries` on an AT_MOST_ONCE op is ignored |
| warning `TOKEN_FORWARD` | `forward_token` on an op exposed on a listener that does not accept user auth |
| warning `FORWARD_TOKEN_UNENCRYPTED` | `forward_token` with no payload-encryption provider: the user token sits unencrypted in the Backend until the call ends |
| warning `QUOTA_KEY_ANONYMOUS` | a quota keyed on `client`/`user`/`tenant` on an op exposed on a listener without client auth |
| warning `QUOTA_NAME_CLUSTER` | an op quota named like a covering cluster quota (calls end `REJECTED/POLICY_INVALID`) |

An op that violates a cap or rule after a later cluster-config change is marked INVALID at node start; calls to it end `REJECTED/POLICY_INVALID`.

## The 14 breaking-change codes

The checker compares the latest revision with the candidate over every type reachable from any op's request, response and declared errors, plus every service and rpc of the package (model: buf's `WIRE_JSON`, slightly stricter).

| Code | Breaking when |
|---|---|
| `MESSAGE_DELETED` | a reachable message no longer exists |
| `FIELD_DELETED` | a field is removed without reserving **both** its number and its name |
| `FIELD_NUMBER_REUSED` | a number removed or reserved earlier is reused with a different name or type |
| `FIELD_TYPE_CHANGED` | scalar, message or enum type of a field changed |
| `FIELD_CARDINALITY_CHANGED` | singular, repeated, map, or explicit presence (`optional`) changed |
| `FIELD_NAME_CHANGED` | `name` or `json_name` changed (JSON compatibility) |
| `FIELD_ONEOF_CHANGED` | a field moved into, out of or between oneofs |
| `ENUM_DELETED` | a reachable enum no longer exists |
| `ENUM_VALUE_DELETED` | a value removed without reserving both number and name |
| `ENUM_VALUE_CHANGED` | the name for a given enum number changed |
| `RPC_TYPES_CHANGED` | an rpc's request or response type changed |
| `EXCHANGE_PATTERN_CHANGED` | `stream` keywords changed |
| `DISPATCH_CHANGED` | effective dispatch changed (UNICAST vs BROADCAST) |
| `RPC_DELETED` | an rpc or service removed while it has live registrations or in-flight calls (otherwise removal is allowed) |

Allowed: adding messages, fields, enum values, rpcs, services; changing any other option (timeouts, retries, delivery, idempotency, authz, expose, errors), subject to the semantic rules; deprecating. **Fix for `FIELD_DELETED` / `FIELD_NUMBER_REUSED`**: never reuse a number; when removing a field write `reserved 3; reserved "old_name";` (both). **Fix for a type or cardinality change**: add a new field with a new number and migrate; if the change is unavoidable, publish a `v2` package. Policy changes apply to new calls only; admitted calls keep the revision and policy they snapshotted.

## Versioning and lifecycle

- A breaking change is a new package (`acme.orders.v2`): an unrelated contract with different ops, served side by side, registered separately by Responders. Run both while Callers migrate.
- `deprecated = true` in a new revision: the gRPC `Accepted` frame carries `deprecated: true`, HTTP responses carry `Deprecation: true`, SDKs log a WARN once per op per process, and the metric `ostrel_deprecated_calls_total{op}` counts them.
- Removing an rpc or service is allowed only when no Responder is registered for it and no non-terminal call exists; otherwise `RPC_DELETED`.
- Retention: the latest `registry.retained_revisions` (default 20) revisions per contract are kept; the latest is never deleted except by deleting the contract.
- Nodes pick up a new revision without a restart (typically under a second).
- Unknown fields in protobuf payloads pass through untouched, so a Caller slightly ahead of the Registry still works. Over JSON unknown keys are rejected unless `json_unknown_fields: IGNORE`.
- `buf.validate` (protovalidate) constraints on fields are enforced natively for a subset: `required`, string `min_len`/`max_len`/`pattern`/`in`/`not_in`, numeric `gt`/`gte`/`lt`/`lte`/`const`, `repeated.min_items`/`max_items`, `enum.defined_only`, bytes `min_len`/`max_len`. Other rules are ignored with a warning; an unenforceable rule of the subset (a bad `pattern`) rejects the push.

## Responder compatibility at registration

A Responder's registration carries the canonical descriptor set and hash its stubs embed. It is accepted only if each op it registers exists in both the Registry's latest revision and its own set with identical request and response type names and exchange pattern, and the breaking-change check passes in one direction (the Responder is an older compatible revision, or a newer additive one). Otherwise: `INCOMPATIBLE_CONTRACT` with the violations. So pushing the contract before deploying a Responder built from a newer additive revision is the order that works.

## Revisions, pinning and diffs

Revision numbers start at 1 per contract and rise on every accepted push whose hash differs from the latest. Each call is validated against a specific revision (a result is never told by a revision it was not produced under). For history, an operator or a person with the viewer role runs:

```sh
ostrel ctl contracts list
ostrel ctl contracts revisions acme.orders.v1
ostrel ctl contracts diff acme.orders.v1 <revision> <against>   # structural diff plus the breaking-change report
ostrel ctl ops get 'acme.orders.v1.Orders/Create'                # the effective policy with the layer each field came from
```

`ostrel ctl ops get` is the quickest way to see what policy a call really gets and which layer set it. Codegen pins the content hash of the contract it was generated from into the stubs, and the stubs declare the SDK runtime range they need; regenerate stubs from the revision you intend to deploy, and keep the contract repository's tags aligned with pushed revisions.

## Publishing from CI with GitHub Actions OIDC

Principle: CI proves who it is with a short-lived OIDC token from GitHub; the cluster trusts GitHub as a **control-plane issuer** and maps token claims to attributes; `registry.ownership` says which attributes may push which package prefixes. CI holds no static secret.

**Cluster side (the operator's, in `ostrel.yaml`; show it to them, you do not apply it):**

```yaml
auth:
  control:
    issuers:
      - name: github
        issuer: https://token.actions.githubusercontent.com
        audiences: [ostrel-control]
        attributes:
          subject: "claims.sub"
          repository: "claims.repository"
          owner: "claims.repository_owner"
          ref: "claims.ref"                 # refs/heads/main on a push to main, refs/pull/<n>/merge on a pull request
                                            # no `roles` entry: the ownership rule below is the whole grant
registry:
  ownership:
    - prefix: "acme.orders."
      allow: >-
        has(control.owner) && control.owner == 'acme' &&
        has(control.repository) && control.repository == 'acme/orders-service' &&
        has(control.ref) && control.ref == 'refs/heads/main'
```

A push is governed by `registry.ownership`: the longest matching prefix decides, and a package with no matching prefix may be pushed only by an `admin`. The same rule decides `contracts:check`, and an identity needs no role for either: the CI identity needs a control issuer and the ownership rule, and no `roles` entry (a role would only open the read surface of the Admin API to it). A token that verifies but is not admitted is refused 403: `ADMIN_ONLY` when no prefix matches the package, `NOT_OWNER` when the matching prefix's rule denies, and `FORCE_REQUIRES_ADMIN` for a non-admin `--force`. Admin gets `--force`; CI should not.

**Pin the identity, not just the repository.** A rule that only compares `repository` admits every branch, every pull request and every workflow of that repository. Mapping the token's `ref` (and `repository_owner`) and requiring `refs/heads/main` in `allow`, as above, lets only a run on the default branch push. (`sub`, `ref`, `repository` and `repository_owner` are claims GitHub puts in the token; an attribute is a CEL expression over `claims`, and ownership and roles see it as `control.<name>`. For an even tighter pin, map `job_workflow_ref` and compare it to the one publishing workflow file; the claim comes from GitHub's token, not from this repository, so confirm it against GitHub's documentation.)

**Why pull requests check offline, not against the cluster.** The ownership rule is evaluated with only `control` and `now`: it cannot tell a `check` from a `push`, and both endpoints run the same ownership step. So any rule that lets a pull request's token check against the cluster also lets it push. With the rule above a pull request's token (its `ref` is `refs/pull/<n>/merge`) is refused on both, which is the safe outcome. Pull-request jobs therefore run `ostrel contract check --offline --config ostrel.yaml ...`: it needs no token and no cluster, applies every step except ownership and the breaking-change check, and uses a copy of the cluster's config the operator provides (policy, caps and servability depend on it). Run the full cluster `check` and the `push` only from the default branch. Pinning the rule for the check job as well is the choice; loosening it to admit pull requests is not (untested by the project; derived from how ownership is evaluated).

**Workflow** (the repository `acme/orders-service` publishes `acme.orders.v1`):

```yaml
name: contract
on:
  pull_request:
    paths: ["proto/**"]
  push:
    branches: [main]
    paths: ["proto/**"]
permissions:
  contents: read
jobs:
  check-offline:                 # pull requests: no token, no cluster
    if: github.event_name == 'pull_request'
    runs-on: ubuntu-latest
    env:
      OSTREL_VERSION: "<the deployed Ostrel version, for example the tag of the image>"
    steps:
      - uses: actions/checkout@v4
      - name: Install ostrel
        run: |
          base=https://github.com/naharoo/ostrel/releases/download/v${OSTREL_VERSION}
          curl -fsSLO "$base/ostrel-x86_64-unknown-linux-musl"
          curl -fsSLO "$base/SHA256SUMS"
          grep ' ostrel-x86_64-unknown-linux-musl$' SHA256SUMS | sha256sum -c -
          install -m 0755 ostrel-x86_64-unknown-linux-musl /usr/local/bin/ostrel
      - run: ostrel contract check --offline --config ci/ostrel.yaml --package acme.orders.v1 -I proto -I vendor proto/acme/orders/v1/orders.proto
  publish:                       # the default branch: check against the cluster, then push
    if: github.event_name == 'push'
    runs-on: ubuntu-latest
    permissions:
      contents: read
      id-token: write            # lets the job request a GitHub OIDC token
    env:
      OSTREL_VERSION: "<the deployed Ostrel version, for example the tag of the image>"
      OSTREL_CONTROL_URL: ${{ vars.OSTREL_CONTROL_URL }}   # the control port; must be an https address reachable from the runner
    steps:
      - uses: actions/checkout@v4
      - name: Install ostrel
        run: |
          base=https://github.com/naharoo/ostrel/releases/download/v${OSTREL_VERSION}
          curl -fsSLO "$base/ostrel-x86_64-unknown-linux-musl"
          curl -fsSLO "$base/SHA256SUMS"
          grep ' ostrel-x86_64-unknown-linux-musl$' SHA256SUMS | sha256sum -c -
          install -m 0755 ostrel-x86_64-unknown-linux-musl /usr/local/bin/ostrel
      - name: Check against the cluster, then push
        run: |
          token=$(curl -fsSL -H "Authorization: bearer $ACTIONS_ID_TOKEN_REQUEST_TOKEN" \
            "$ACTIONS_ID_TOKEN_REQUEST_URL&audience=ostrel-control" | jq -r .value)
          echo "::add-mask::$token"
          export OSTREL_TOKEN=$token
          ostrel contract check --package acme.orders.v1 -I proto -I vendor proto/acme/orders/v1/orders.proto
          ostrel contract push  --package acme.orders.v1 -I proto -I vendor proto/acme/orders/v1/orders.proto
```

The one token is minted on `main` (its `ref` is `refs/heads/main`) and serves both commands; the pull-request job has no `id-token` permission at all.

Notes: the `audience` of the requested token must be one of the issuer's `audiences`; each attribute comes from the claim of the same name in the GitHub token; the contract file layout (`proto/acme/orders/v1/orders.proto` with `import "ostrel/options.proto"` resolved through `vendor/ostrel/options.proto`) mirrors the package path; pin the `ostrel` binary to the deployed version so the compiled-in rules match the cluster's. On pull requests run only the offline check (above). The control port is normally internal: if runners cannot reach it, ask the operator for a path (self-hosted runner, VPN, or a proxy that terminates TLS in front of the control port; the port itself is plaintext). `OSTREL_CONTROL_URL` must therefore be an `https://` address: the CLI refuses to send a token over `http://` to a host that is not this machine unless `--insecure-http` is given, and CI should not use that flag. Everything on the cluster side is the operator's to apply: the ops skill `ostrel-ops` covers `auth.control` and `registry.ownership` in full.
