# 0741. The addresses of a host share the connect bound in turn

- Status: Accepted. Amends [0639](0639-the-sdk-owns-the-connection-under-its-generated-client.md)
- Date: 2026-12-18

## Context

The sdk's dialer resolves an endpoint's host and connected to its addresses one after the other under the one `connect` bound of the client. A black-holed address, or a dead IPv6 route ahead of a live IPv4 address, used the whole bound and failed the dial, where `tonic`'s connector split the bound and fell back after 300 ms ([ADR 0639](0639-the-sdk-owns-the-connection-under-its-generated-client.md)). The captures of the `kind` acceptance saw every connection to the data NodePort made to the node's IPv6 address stay unanswered and every one to its IPv4 address established ([ADR 0651](0651-ipv6-connections-to-the-nodeport-of-the-kind-node-go-unanswered-and-what-made-the-session-open-fail-is-not-established.md)); a dialer that tried the IPv6 address first spent the whole bound on it.

## Decision

`reach` in `ostrel-sdk/src/channel.rs` starts the bound before it resolves the host, so that the time the resolution took is not there for the addresses to share, and hands what is left to `connect_in_turn`, which connects to the addresses in the order the resolver gave them and gives each the share of what is left of the bound that its position leaves it: the bound divided by the number of addresses left, so the last address has everything that is left and the first of two has half. An address that fails at once costs the ones after it nothing; one that fails or is silent after some time costs them that time, taken from what is left. The whole of the TCP connections never takes more than the bound, and the TLS and HTTP/2 handshakes still run under the outer bound of the attempt, so a dial ends within `bounds.connect` as before. A host that resolves to no address is refused without a wait. The failure of the last address names why.

## Consequences

A client of a host whose first address is dead reaches the live one after its share of the bound (5 s of the default 10 s with two addresses) and no longer fails. Lowering `bounds.connect` lowers that wait in proportion. The choice is sequential, not a race of the addresses: a parallel connect (happy eyeballs) needs a rule for which stream to keep and a delay between the starts, and the share answers the row with no rule that is not already in the bound.

This resolves what [ADR 0651](0651-ipv6-connections-to-the-nodeport-of-the-kind-node-go-unanswered-and-what-made-the-session-open-fail-is-not-established.md) recorded for the dialer: an unanswered IPv6 address no longer ends a dial that has an IPv4 address behind it.

## Alternatives considered

Happy eyeballs, rejected as above. A fixed short timeout for every address but the last, rejected because a slow but live route would then never connect.
