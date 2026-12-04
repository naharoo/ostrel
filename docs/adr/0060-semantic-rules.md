# 0060. Semantic rules: what they judge, where they point and how they report

- Status: Proposed
- Date: 2026-12-03

## Context

Before a contract is accepted, and whenever a node reloads a revision, every op's effective Op Policy must satisfy the semantic rules of [spec §9.6](../spec/09-registry.md). Each rule has an immutable rule code. Three rules are warnings, the others errors. Errors are reported as `{path, code, message}`, with paths built from descriptor element names, e.g. `acme.orders.v1.Orders/Create#ostrel.op.retry.retry_on` ([§9.5](../spec/09-registry.md)).

The spec does not say:

- which value a rule judges when a value is inherited from a lower policy layer;
- which element path a violation gets, in particular for a value set in `(ostrel.service_defaults)`, in the cluster defaults or by a built-in default;
- what "set" means for the two warnings about ignored settings, given that every field of an effective Op Policy has a value;
- the boundaries of several rules: non-finite numbers, unknown enum numbers in quotas, how `key_field` paths are spelled, and when a rule applies at all.

The rules that judge values on purpose left unchecked by the Op Policy model ([ADR 0048](0048-op-policy-model-layer-merge-and-caps.md)), for example `retry.max_attempts: 0`, belong here.

## Decision

### Input and output

- `SemanticRules::check` takes the ops of one contract. Each op is a `ResolvedOp`: the rpc's `prost_reflect::MethodDescriptor` with its `EffectiveOpPolicy` as `ClusterPolicy::resolve` returns it. Rules never read contract options themselves.
- The descriptor gives the exchange pattern (the shared `contract_descriptor::exchange_pattern`), the request message type (`IDEMPOTENCY_FIELD`) and the contract's descriptor pool (`ERRORS_RESOLVE`).
- `SemanticRules` also holds the cluster's Listeners (`TOKEN_FORWARD`) and a `CelCompiler` under the cluster's CEL limits (`SCOPE_IDENTITY_ONLY`).
- The result is every violation of every op. Errors make `SemanticRuleErrors`, which also carries the warnings. Its error list is a `NonEmpty`, so the error cannot be built without an error. A contract with only warnings is accepted, and the warnings are returned.
- Violations are ordered by op, in the order the ops are given, then by rule, in the order of the rule table (`SemanticRule::ALL`). A rule that is broken in several ways reports each way as its own violation, in a fixed order.
- `SemanticRule` is a closed enum. `code()` is the one place each code is spelled, and `severity()` is the one place that says whether a rule is an error or a warning.

### Element paths

- Paths are the shared `contract_descriptor::ElementPath`, built with `ElementPath::option`. Each violation points at the option field whose value the rule judges. Paths use the `OpOptions` field names (`PolicyField::path`). `IDEMPOTENCY_FIELD` points at `idempotency.key_field` and `STREAM_OPTIONS_STREAMING_ONLY` at `stream`.
- A value that came from `(ostrel.service_defaults)` points at the service: `acme.orders.v1.Orders#ostrel.service_defaults.<field>`.
- A value from any other layer points at the rpc: `acme.orders.v1.Orders/Create#ostrel.op.<field>`. For a built-in or cluster value, that is where the contract author overrides it. It is also the path when the judged field is missing, for example `ALO_REQUIRES_IDEMPOTENCY` at `idempotency.source` and `PREFERRED_NEEDS_GROUPS` at `group_selection.preferred`.
- The judged field of each rule:

  | Rule | Field |
  |---|---|
  | `ALO_REQUIRES_UNARY`, `STREAM_ALO` | `delivery` |
  | `ALO_REQUIRES_IDEMPOTENCY`, `IDEMPOTENCY_REQUIRES_UNARY` | `idempotency.source` |
  | `IDEMPOTENCY_FIELD` | `idempotency.key_field` |
  | `DEDUP_WINDOW_LT_TIMEOUT` | `idempotency.window` |
  | `BROADCAST_REQUIRES_UNARY` | `dispatch` |
  | `GROUP_SELECTION_UNICAST_ONLY` | `group_selection.mode` |
  | `PREFERRED_NEEDS_GROUPS` | `group_selection.preferred` |
  | `TARGET_ONLY_TARGETED` | `group_selection.target` |
  | `COLLECT_BROADCAST_ONLY` | `collect.policy` |
  | `QUORUM_VALUE` | `collect.quorum` |
  | `RETRY_SAFETY` | `retry.retry_on` |
  | `RETRY_STREAMS` | `retry.max_attempts` |
  | `RETRY_VALUES` | the broken one of `retry.max_attempts`, `retry.backoff.initial`, `retry.backoff.multiplier`, `retry.backoff.max` |
  | `ATTEMPT_TIMEOUT`, `WAIT_LT_TIMEOUT`, `PROGRESS_INTERVAL` | `attempt_timeout`, `wait_for_responder`, `progress_interval` |
  | `SCOPE_IDENTITY_ONLY` | `idempotency.scope` |
  | `STREAM_OPTIONS_STREAMING_ONLY` | `stream` |
  | `ERRORS_RESOLVE`, `QUOTA_DEFINITION` | `errors`, `quotas`; the message names the entry |
  | `REDELIVERIES_ALO_ONLY` | `max_redeliveries` |
  | `TOKEN_FORWARD` | `forward_token` |

### What the rules judge

- **Errors judge the effective value, whatever layer supplied it.** For example, an `AT_LEAST_ONCE` or idempotency setting in `(ostrel.service_defaults)` that a streaming rpc inherits is an error, because the alternative is to ignore it silently.
- **The two warnings about ignored settings judge only the rpc's own `(ostrel.op)`.** `STREAM_OPTIONS_STREAMING_ONLY` warns when the `(ostrel.op)` of a request-response rpc sets any `stream` field, once per op. `REDELIVERIES_ALO_ONLY` warns when the `(ostrel.op)` of an `AT_MOST_ONCE` rpc sets `max_redeliveries`. Service and cluster values are defaults for the ops that use them. Warning every unary or `AT_MOST_ONCE` op that inherits them would be noise.
- `TOKEN_FORWARD` applies only when `forward_token` is true. It warns once for each exposed label and each Listener that serves the label with `accept_user_auth: false`: labels in `expose` order, then Listeners in config order. A label that no Listener serves is left to the servability check.
- `IDEMPOTENCY_REQUIRES_UNARY` and `DEDUP_WINDOW_LT_TIMEOUT` apply only to idempotent ops, that is, ops whose `idempotency.source` is set. A non-idempotent op never uses its dedup window, and the built-in 1 h window would otherwise reject every op with a longer `timeout`.
- `SCOPE_IDENTITY_ONLY` judges every op's effective scope, idempotent or not. The scope is compiled in the `Scope` CEL environment of `ostrel-auth`, the one home of the identity-only rule. Only `CompileError::RequestInIdentityOnlyScope` maps to this code. Every other compile error is left to the CEL step of the pipeline. The checker stops at the first error, so a scope that fails earlier for another reason reports `SCOPE_IDENTITY_ONLY` only after that is fixed. A comprehension variable named `request` is not a reference to `request`.
- `GROUP_SELECTION_UNICAST_ONLY`: a group selection is "set (non-default)" when its mode is not `ANY`. `preferred` groups select nothing without the `PREFERRED` mode, and a `target` without `TARGETED` breaks `TARGET_ONLY_TARGETED`.
- `QUORUM_VALUE`: an unset `collect.quorum` breaks the rule like `0` does.
- `RETRY_SAFETY` applies whatever `max_attempts` is. It reports one violation per op and lists the unsafe conditions. The safe conditions are one constant, also used in the message.
- `RETRY_VALUES` [SD]: `backoff.multiplier` must be finite as well as at least 1.0. NaN and infinity are rejected, since backoff arithmetic on them is undefined or overflows.
- `ATTEMPT_TIMEOUT` judges only a set `attempt_timeout`. An unset one is bounded by caps ([ADR 0057](0057-cluster-policy-problems-and-never-empty-error-lists.md)).
- `PROGRESS_INTERVAL`: the 5 s floor is one constant. Each bound that is broken is its own violation.
- `ERRORS_RESOLVE`: a name is resolved relative to the op's package first, then as a fully-qualified name, against the contract's whole pool, dependencies included. A name of an enum or of nothing does not resolve. Two entries that resolve to the same message type are duplicates, even when spelled differently, and every later entry is reported.
- `QUOTA_DEFINITION` [SD]: besides the limits of each kind, a quota without a kind, with an unknown kind number or with an unknown mode number breaks the rule. `rate_per_second` must also be finite. Quota names unique per op belong to the naming step and are not checked here.
- `IDEMPOTENCY_FIELD`: the path is split on `.` and matched by protobuf field names, not JSON names. An empty path or an empty segment breaks the rule. Members of a `oneof` and proto3 `optional` fields are singular. `bool`, `float`, `double`, enums and messages are not key types. A message lists the offending field by its full name and its type as `.proto` spells it.
- `ALO_REQUIRES_UNARY` and `STREAM_ALO` state the same condition, since delivery is either `AT_MOST_ONCE` or `AT_LEAST_ONCE`. Both are reported, because each code is normative and a client may match on either.

## Consequences

- The pipeline step that resolves effective policies can pass them straight to `SemanticRules::check`. Startup re-validation can use the same function to mark ops INVALID.
- The options of a service and an rpc are read with the shared `contract_descriptor::read_service_defaults` and `read_op_options` ([ADR 0061](0061-breaking-change-check-and-responder-compatibility.md)), which keep custom options ([ADR 0045](0045-descriptor-canonicalisation.md)); the push and check pipeline resolves each op's policy from them and passes it to `SemanticRules::check`. The tests resolve their contracts the same way.
- An op cannot unset an inherited idempotency key source, group selection `target` or non-empty list. A service with streaming rpcs therefore cannot put idempotency in `(ostrel.service_defaults)`. A cluster default `target` makes every op that does not use `TARGETED` mode break `TARGET_ONLY_TARGETED`. The maintainer decided to keep it so: no layer can unset a field, and such settings belong on the rpcs that need them (spec [§10.1](../spec/10-op-policy.md)). An explicit unset, or inheritance scoped to the ops a setting suits, was declined.
- No new dependency: `prost-reflect` and the dev-dependency `protox` were already in `ostrel-registry`.

## Alternatives considered

- **Judge only values the contract sets.** Rejected: an inherited `AT_LEAST_ONCE` or idempotency on a streaming op would be silently ignored.
- **Point every violation at the rpc.** Rejected: the fix for a service default is in the service's options, and the CLI maps paths back to source lines.
- **Warn about service-level stream options and `max_redeliveries` too.** Rejected: services that mix exchange patterns or delivery modes would get a warning on every op the default does not apply to.
- **Report only one of `ALO_REQUIRES_UNARY` and `STREAM_ALO`.** Rejected: choosing one would hide a normative code.
- **Find `request` references with a walk of our own over the parsed expression.** Rejected: it would duplicate the identity-only rule that the CEL checker already owns.
