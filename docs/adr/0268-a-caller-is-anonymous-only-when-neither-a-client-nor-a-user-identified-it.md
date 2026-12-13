# 0268. A caller is anonymous only when neither a client nor a user identified it

- Status: Accepted. Confirmed by the maintainer on 2026-12-13. Amends [0203](0203-a-quota-keyed-by-who-calls-warns-where-a-listener-takes-callers-nobody-identified.md). Amended by [0278](0278-the-anonymous-key-warning-describes-the-caller-a-listener-without-client-auth-admits.md): the wording of the warning, [0291](0291-the-consequences-of-adrs-0267-0268-0271-0273-and-0280-are-corrected-here-and-not-in-place.md)
- Date: 2026-12-13

## Context

Decision 3 of M4 and [§31](../spec/31-milestones.md) say that callers "with no client identity" share one quota counter, where today a quota whose key computes to `""` is left out of the call. The wording predates user tokens reaching the data plane. A caller that holds a user token alone has no client identity and is nevertheless fully identified by its user. Read literally, every such caller would be counted under one shared counter, and any single user could exhaust the quota of all of them.

The decision also requires that "the caller is anonymous" never be inferred from the value of a quota key: an identified caller whose key happens to compute to `""` still applies no quota.

## Decision

A caller is **anonymous** only when neither a client nor a user identified it. This narrows decision 3, whose "no client identity" is read as "no identity at all". A caller identified by a user token alone is not anonymous, and its quota keys read `user.*` as they always have. A caller identified by a client alone is not anonymous either.

The fact is the field `anonymous` of the `Caller` that admission identifies. It is set where the caller is made, from whether a client was identified (a client token, or the tokenless client of an open auth) and whether a user token was verified; nothing reads it back from a key. `Caller` rather than the call context carries it because the call context borrows its caller, so a second copy could disagree with the first.

When a quota key computes to `""` for an anonymous caller, the quota is applied under the reserved key `<anonymous>`, which every anonymous caller shares. An identified caller whose key computes to `""` applies no quota, as before. A key that cannot be computed still rejects the call, and a key that computes to something is used as it is.

The counter that anonymous callers share cannot be reached by a computed key. The quota records that it is anonymous, and the hash that names its state in the Backend and in the node's ledger is taken over a name tagged `a` in front of the tag of an op's own quota (`o`) or a cluster quota (`c`). A quota keyed on the text `<anonymous>` by an identified caller therefore has a counter of its own.

The `QUOTA_KEY_ANONYMOUS` warning ([ADR 0203](0203-a-quota-keyed-by-who-calls-warns-where-a-listener-takes-callers-nobody-identified.md)) said that a key computing to `""` for a caller nobody identified left the quota out of that caller's calls. That is no longer true, so it says that all such callers are counted under one counter shared by them. The wording of the other two clauses is unchanged, except that the clause for a key that depends on the call names the counter where it named leaving the quota out.

## Consequences

- No caller identified by a user token is ever counted as anonymous; tests put the anonymous, client-only, user-only and client-and-user callers side by side so that none can cover for another.
- Admission today refuses a call that carries neither a client token nor a user token on a listener that requires no client auth (`UserTokenRequired`), and every other listener identifies a client, so no call reaches the quota stage as anonymous yet. The rule is built, tested at the quota and at identification, and waits for a path that admits such a caller. The maintainer should confirm that this narrowing of decision 3 is what was meant.
- The warning wording changes for every `config check` and push that raised it before.

## Alternatives considered

- **Read decision 3 literally.** Rejected: it lets one user exhaust the quota of every other user holding no client token.
- **Substitute the sentinel key without a separate hash domain.** Rejected: a key that an identified caller can compute would then share the anonymous counter.
