# 0044. CEL library and compile-time checking

- Status: Accepted. Config limits type renamed by [0056](0056-config-value-types-after-the-config-audit.md)
- Date: 2026-12-03

## Context

Every CEL expression ([§25.6](../spec/25-auth.md)) is compiled in a **CEL environment** that fixes its variables. It is checked at config load or contract push, and evaluated under `auth.cel.max_expression_length`, `max_cost` and `eval_timeout`. The spec names the cel-rust project and says ([§25.6.4](../spec/25-auth.md)): if the library lacks a full static type checker, Ostrel must walk the AST to check `request.<path>` against the request message descriptor, check top-level variables, and check that functions exist with the right arity. It must also evaluate each **contract expression** once against a default request (the **default-request probe**).

cel-rust's current release is `cel` 0.16.1 (MIT). `cel-interpreter` stopped at 0.10 in 2025. 0.16.1 offers:

- a parser that expands the standard macros and enforces a recursion limit of 96;
- an interpreter;
- function declarations with overload signatures (argument count, receiver style, declared result type);
- an `Interrupt` hook. The interpreter polls it once per comprehension iteration, and once it trips it fails the whole evaluation, so `||` and `&&` cannot absorb it;
- an optional comprehension-iteration budget.

It has **no static type checker and no cost estimator**: `Env::compile` only parses.

## Decision

**Library.** `cel` 0.16.1 is used with only its `regex` and `chrono` features. One `cel::Env` serves the whole process: the standard library with optional-value syntax disabled, plus the `strings` extension. Compiled expressions share it.

**Dialect** [SD reading of [§25.6.1](../spec/25-auth.md)]. Expressions may call:

- the CEL standard library, without the `optional` library;
- exactly the `strings` extension functions the spec lists: `split`, `lowerAscii`, `upperAscii`, `replace`, `trim` and `join`;
- `matches`, which uses the `regex` crate: RE2 syntax, linear time.

The extension's other functions (`charAt`, `indexOf`, `substring`, `format`, `strings.quote`, …) are rejected as unknown functions. Widening the dialect later never breaks a pushed contract; narrowing it would. Message construction (`pkg.Msg{…}`) is rejected.

**Compile-time checking**, in `ostrel-auth` (`CelCompiler`). The checker walks the parsed AST and infers each node's shape. It rejects the following, each with its own `CompileError` variant:

- unknown variables (`request` in a scope expression is `RequestInIdentityOnlyScope`, the `SCOPE_IDENTITY_ONLY` rule);
- unknown fields of `request` and of the structured identities `client`, `op`, `call` and `caller`, found by resolving them against the message descriptor through nested messages, repeated elements, map values and comprehension variables;
- selection or indexing into values that have no fields, such as scalars, lists, timestamps, maps with non-string keys and messages indexed with `[]`;
- iteration over non-iterables;
- unknown functions and calls with no overload for that argument count and call style;
- results that cannot be of the environment's result type (bool, string, or attribute value);
- expressions longer than `max_expression_length` bytes.

Functions and operators the checker cannot type yield `dyn`, which passes. Type errors beyond that are left to the default-request probe.

**Request representation.** At evaluation, `request` is a map keyed by proto field name:

- a field with explicit presence (a message field, `optional`, a `oneof` member) is a key only while set, so `has()` reports presence;
- every other scalar is always present, holding its default while unset;
- repeated fields are lists and map fields are maps;
- enums are ints;
- `google.protobuf.Timestamp` and `Duration` are CEL timestamps and durations;
- other well-known types (wrappers, `Struct`, `Any`) are plain messages.

Unlike CEL's protobuf semantics, reading through an unset message field is a missing-value error, not a default instance. Authorization rules then deny and scope, target and key expressions reject, which never grants more than intended. A request is evaluated only against the exact descriptor it was compiled for (`RequestTypeMismatch` otherwise). An expression compiled with `RequestSchema::Unavailable` (a config default such as `auth.authz.default_call`) may not reference `request` at all.

**Cost** [SD]. One cost unit is one evaluated AST node. Outside comprehension loops each node is evaluated at most once. Each comprehension iteration evaluates at most one loop condition and one loop step. So an evaluation costs at most `single_pass + iterations × per_iteration`. Compilation rejects an expression whose `single_pass` exceeds `max_cost`. At runtime, the iterations left after one pass, `(max_cost − single_pass) / per_iteration`, are counted through the `Interrupt` hook. Going over them fails with `CostLimitExceeded`. Function calls cost one unit, whatever their arguments' sizes.

**Timeout.** `eval_timeout` is enforced cooperatively, without threads. The same `Interrupt` checks a monotonic deadline on every comprehension iteration and fails with `Timeout`. Outside comprehensions CEL has no loops, so evaluation time is bounded by the expression's size and its inputs. The guarantee is therefore: **an evaluation never performs a comprehension iteration after its deadline**. A single long function call (a regex match or `split` over a large request string) is not interrupted midway; its time is linear in its input, and payloads are size-limited before evaluation. A result produced after the deadline without crossing an iteration check is accepted.

**Default-request probe** (contract expressions only, `compile_contract_expression`). The probe evaluates the expression once with:

- every request field at its default;
- an empty client, user, op, call and caller;
- `tenant` and `group` set to `""`;
- `now` set to the Unix epoch.

Missing-value errors are tolerated: absent map keys, unset message fields, and [SD] list indexes past the end of a default (empty) repeated field. Every other error rejects the expression, including errors that only default values cause (division by zero) and a result of the wrong type. Config expressions are not probed. Their identities are not empty in practice, and a probe could reject valid expressions such as `int(client.id) > 0`.

**Evaluation errors** (`EvaluationFailureEffect`), per [§25.6.3](../spec/25-auth.md):

- authorization rules deny;
- scope, target, quota key and tenant expressions reject with `INVALID_ARGUMENT`;
- an attribute mapping leaves the attribute absent.

Where the spec is silent [SD]: a federation `condition` or `client_id` error refuses the client assertion (`invalid_client`), and a control role or registry ownership error grants nothing.

## Consequences

- Type errors in `request` paths, identity fields and function calls are caught at push or config load, with the path and field in the error. Overload argument types are not checked statically. The probe catches those on the branch a default request takes.
- `CompiledExpression` is `Send + Sync` and cheap to clone; evaluation builds the CEL values of its variables per call.
- The timeout cannot preempt a single long built-in function call.
- `cel`'s `chrono` feature, needed for timestamps (`now`) and durations, pulls in `chrono`. RUSTSEC-2026-0543 flags `chrono` as unmaintained; it reports no known vulnerability. With the maintainer's approval, `deny.toml` ignores that advisory, with its reason. The exception is revisited when `cel` drops `chrono`.
- The config schema (`ostrel-config`) is the only home of the `tenancy.tenant`, `auth.authz.*` and `auth.cel.*` defaults. `ostrel-auth` builds its limits from the config's values (`CelLimits: TryFrom<&ostrel_config::CelLimits>`), and keeps only the default dedup scope expression, which is not a config key.
- Identities in CEL variables use the shared identifier newtypes (`OpId`, `CallId`, `GroupName`) and become strings only when bound. Free-text values (tenant, scope, client id, user issuer and subject) stay `String`.
- Upgrading `cel` must re-check the standard function set against the dialect, because new standard functions become callable automatically.

## Alternatives considered

- **`cel-interpreter` 0.10**: superseded by `cel`. It lacks the interrupt hook, so it cannot bound evaluation time without threads.
- **A cost model that charges argument sizes** (cel-go style): it needs a type-aware runtime cost tracker that cel-rust does not expose. Node counting plus payload size limits bounds work without it.
- **Probing config expressions too**: rejected because it can refuse valid expressions over identities that are never empty in practice.
- **Allowing the whole `strings` extension**: rejected because the spec lists six functions, and a narrower dialect can be widened later without breaking contracts.
