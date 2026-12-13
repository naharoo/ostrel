# 0203. A quota keyed by who calls warns where a Listener takes callers nobody identified

- Status: Accepted. Amended by [0268](0268-a-caller-is-anonymous-only-when-neither-a-client-nor-a-user-identified-it.md) and [0269](0269-the-unencrypted-forward-token-warning-is-a-rule-of-its-own-and-the-anonymous-key-warning-reads-the-resolved-tenant.md)
- Date: 2026-12-09

## Context

What a call does with a quota key it cannot use depends on why. A key that computes to `""` leaves the quota out of the call. A key that cannot be computed, because it reads a field that does not exist (`user.subject` of a caller without a user, `client.labels.team` of a client without that label), rejects the call with `QUOTA_KEY_UNRESOLVED`; the core pins both. A caller nobody identified has an empty `client`, `user` and `tenant`, so a quota keyed by who calls is left out of its calls or rejects every one of them. The rules stay; a person should be told where each bites, and the first version of the warning said "not applied" of both.

## Decision

- How a key reads for a caller nobody identified is one classification with one home, `CelCompiler::anonymous_caller_key` of `ostrel-auth`, which evaluates the key the way a call evaluates it (the same compiled expression, with the empty `client`, `user` and `tenant`), so the warning cannot drift from the core: `ReadsNoCaller` (the key names none of the three: never a warning), `LeftOut` (it computes to `""`), `Rejected` (evaluating it fails), `Applied` (it computes to something: the callers nobody identified share one key, never a warning) and `Undetermined` (it also names `request`, `op` or `now`, or does not compile, so only a call can tell). The core's behaviour for the first four is pinned by name beside the classification, in `ostrel-core` (`a_key_that_cannot_be_computed_for_a_caller_nobody_identified_is_what_the_warning_says_it_is`, `a_key_that_computes_to_nothing_for_a_caller_nobody_identified_is_what_the_warning_says_it_is` and the `Applied` one): the same key is classified and resolved by a call.
- Names in a key are read from the parsed expression, so a string literal or a variable of a macro that merely has such a name does not count.
- One rule code, `QUOTA_KEY_ANONYMOUS`, a warning, with a text for each outcome: the quota is left out of that caller's calls; every call of that caller is rejected with `QUOTA_KEY_UNRESOLVED`; or, for `Undetermined`, either of the two depending on the call. The clause of each text has one home, `AnonymousCallerKey::warning`.
- An op quota warns for each of its exposed labels and each Listener that serves the label with `require_client_auth: false`, at the op's `quotas`, quotas in the op's order, labels in `expose` order, Listeners in config order. A contract push and a contract check answer it in their `warnings`, which is where every semantic warning already travels, so the shape of the answer is unchanged and the push still succeeds with the revision it would have written.
- A cluster quota applies by op glob, and which labels an op is exposed on is known only from its contract, so `ostrel config check` warns for each cluster quota whose key is classified and each Listener with `require_client_auth: false`, whatever its labels. The warning is not raised by a push: the cluster's quotas are not in the contract.
- The classification takes the tenant of a caller nobody identified as `""`, which is what the default `tenancy.tenant` gives; a cluster that configures a `tenancy.tenant` that gives such a caller another tenant gets a warning that is wrong for a key that reads `tenant` (`docs/DEFERRED.md`).
- Nothing about a call changes.

## Consequences

An operator learns at `config check` and at a push whether a per-client quota leaves anonymous callers unlimited or rejects them, and which. The shared counter for such callers is decided with user tokens.
