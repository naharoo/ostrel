# 0265. A client token identifies its client on a listener that requires no client auth, and only the admission of a call needs a user token

- Status: Accepted. Amends [0263](0263-user-tokens-are-verified-at-admission-by-the-issuers-of-auth-user-and-a-public-listener-requires-one.md)
- Date: 2026-12-13

## Context

[§17.4](../spec/17-cancellation-detach-attach.md) makes `on_behalf_of` optional for attach, get and cancel, "so expired user tokens never block re-attach of long calls": an SDK re-attaches with its client token only. On a listener with `require_client_auth: false` the edge judged a client token that was offered and then discarded it, and refused a request with an empty `on_behalf_of` as `UserTokenRequired`. A long call made on a public listener therefore could not be re-attached with the client token alone. [0263](0263-user-tokens-are-verified-at-admission-by-the-issuers-of-auth-user-and-a-public-listener-requires-one.md) says a public listener requires a user token; that is about admitting a call.

## Decision

A client token that is offered on a listener with `require_client_auth: false` is judged as everywhere and identifies its client, with no user, for `Attach`, `GetCall` and `Cancel`. The requirement of a user token applies to admitting a new call: an `Invoke` there carries a user token. A request that offers no usable identity at all (no client token and no user token) is still refused `UserTokenRequired`.

## Consequences

- A call made on a public listener can be re-attached, read and cancelled with its client token alone, as §17.4 says.
- The party of such a request is its client alone: the attach and cancel rules judge it as they judge any client-only party.
- §23.1 states the rule as the code has it.
