# 1007. An error the runtime did not expect is a bug and is thrown on, and no seam is added to inject one

- Status: Accepted
- Date: 2026-12-19

## Context

Several places catch an error to turn the expected kinds into a failure of the call. The remainder would be bugs of the runtime. Each such catch would need a test with an error injected, and no real path delivers one.

## Decision

`must(error, guard)` returns the error where it is the expected kind and throws it otherwise; it is the one home of the rule. No injection seam is added for an unexpected error: it would be a speculative abstraction that tests plumbing. The rule is pinned once, in the doc comment of `must`. Three earlier per-site tests of the rethrow were deleted because they never ran: they were written and removed in one edit on a false premise, since the gateway wraps token failures as `RpcFailed.noToken`, so a non-`RpcFailed` error cannot reach those sites.

## Consequences

An unexpected error surfaces as itself, at the site, with its stack. If a real path ever delivers one, the path gets a test; the seam does not.
