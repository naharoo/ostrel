# 0632. A grant the Backend did not take is granted again at the next poll

- Status: Accepted. Amends [0246](0246-the-wire-credits-are-additive-the-grant-is-cumulative-and-the-node-that-grants-a-channel-keeps-the-total.md)
- Date: 2026-12-17

## Context

A failed grant was logged and the unconfirmed total was granted again only with the next credits of the client, so a receiver that waited for items its sender could not send without that grant waited for the idle timeout.

## Decision

`ChannelGrants` keeps whether its last grant of the total was taken, and a call that adds nothing grants the total again while it was not (the caller's regrant at its next pass was a no-op until this). The Responder's Session marks the stream whose grant the Backend refused and, once its poll is due, parks a grant of nothing. `grant` keeps the larger value, so a repeat is harmless.

## Consequences

One extra Backend call per refused grant.
