# 0275. A refused user token is logged with the values it chose escaped and cut, and its issuers' keys are refreshed in the background

- Status: Accepted. Amends [0263](0263-user-tokens-are-verified-at-admission-by-the-issuers-of-auth-user-and-a-public-listener-requires-one.md)
- Date: 2026-12-13

## Context

[0263](0263-user-tokens-are-verified-at-admission-by-the-issuers-of-auth-user-and-a-public-listener-requires-one.md) said in decision 2 that the reason a user token was refused "reaches the node's log, … never the token or a part of it". Two edits of that decision after it was accepted said more (the timing of a refusal, and that the issuer the token names is logged where the node trusts it) and a third (decision 5) added the refresh of the keys of the user issuers. A decision of an accepted ADR is not edited; this ADR carries what those edits said, and corrects what the code did.

The reason is the `Display` of the error, and three of its messages printed a value the token chose, raw: the token's `iss` (`no token issuer trusts issuer`, `issued by`), its `alg` (`HMAC algorithm`, `unsupported algorithm`) and, unbounded, its `kid`. On a plain-text log formatter an `iss` holding a line break or a terminal escape forges a log line, and only the header size limit bounds its length. `iss` and `alg` are parts of the token, so the sentence that the log never holds "a part of it" was false.

## Decision

1. **What a refusal logs** (replaces decision 2 of [0263](0263-user-tokens-are-verified-at-admission-by-the-issuers-of-auth-user-and-a-public-listener-requires-one.md) on this point). One line at `INFO` for each refused user token, at `WARN` while the keys of the issuer are unavailable, carrying the configured issuer the token names where the node trusts it (else `none trusted`) and the reason. The reason may quote three values the token chose: its `iss`, the `alg` of its header and its `kid`. A value a token chose reaches a message only through `Untrusted`: quoted and escaped as a `Debug` string, so that no line break or terminal escape in it can forge a line, and cut to 64 characters with a mark when longer. Nothing else of the token, and no part of its signature or claims, is logged. The caller is told none of it.
2. **The detail the caller reads reveals nothing of the issuer configuration, and the time a refusal takes may.** An unknown `iss` is refused before any key lookup, so a refusal that takes no fetch tells that the node trusts no such issuer; `DEFERRED.md` holds the row (decision 2 of [0263](0263-user-tokens-are-verified-at-admission-by-the-issuers-of-auth-user-and-a-public-listener-requires-one.md) as first written).
3. **The refusal line is not throttled.** One line for each refused token is what an operator reading a wave of bad tokens needs, and a throttle needs a clock and a state for each reason, hides how many tokens were refused and can be turned against the operator by a caller who spends the allowance on noise. What bounds the volume is what bounds the requests (connections and streams of a listener, the quotas) and the size of each line, which decision 1 fixes. `DEFERRED.md` says it.
4. **The key sets of the user issuers are warmed and then refreshed every `jwks.refresh_interval`** (replaces decision 5 of [0263](0263-user-tokens-are-verified-at-admission-by-the-issuers-of-auth-user-and-a-public-listener-requires-one.md)), by the background task that warms control issuers and federation entries, on the node's injected clock. While that task runs, an admission is served the keys held whatever their age and waits on no fetch for it; a `kid` the cache does not hold still fetches, within `min_refetch_interval`.

## Consequences

- The messages of `IssuedTokenError`, `AlgorithmError`, `ClaimError` and the key selection errors quote their value in `Debug` quotes, not backticks. The control plane's audit line carries the same message, escaped by the same rule.
- A value that is long is cut, so an operator cannot read a whole `iss` of 10 000 characters from the log; the cut is the point, and the configured issuer the line also names is always whole.
- A new message that quotes a token's value goes through `Untrusted`; a test per message pins the escaping and the cut.
