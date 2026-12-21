# 0744. ostrel dev takes a control bind and says so loudly where it is not loopback

- Status: Accepted. Amends [0683](0683-ostrel-dev-has-no-control-bind.md). Amended by [0901](0901-ostrel-dev-takes-a-data-bind-and-says-so-loudly-where-it-is-not-loopback.md)
- Date: 2026-12-18

## Context

Decision 35 of M7 allows an override of the loopback bind of a dev node's control port, and [ADR 0683](0683-ostrel-dev-has-no-control-bind.md) did not build it: nobody needed a dev node reachable from another machine. A dev node's UI has no login and its control port accepts any bearer token as an admin, which is why a dev node refuses every bind that is not loopback. Sharing a dev node, for instance with a colleague or a container, needs the one override.

## Decision

`ostrel dev --control-bind HOST:PORT` replaces the control port's bind, whatever the config file says: the flag wins over the file, so a file whose `control.bind` is not loopback is accepted when the flag names a loopback one. A dev node refuses a control bind that is not loopback unless the flag gave it; nothing else lifts the refusal (the config file alone cannot, and `serve` has no such flag). The flag opens the control port only: a listener or the ops port that is not loopback is still refused, and the refusal names each by its config key.

A control bind that is not loopback is an exposure the node announces before it listens: the banner gains a line that names `--control-bind` and the address and says that whoever reaches it is an admin of the node with its login-less UI, and the heading of the addresses says "loopback only, except the control port". A loopback value changes the address and nothing else. The start of the node checks the loopback rule again on the settings it is given, so settings that carry a non-loopback control bind the flag did not give are refused at the start, as before: the exposure the settings record opens the control port only while it is equal to the control bind, so an embedder that sets a different non-loopback bind, or moves the ports to free ones, keeps the pair or is refused.

## Consequences

Sharing a dev node is one flag and a banner nobody can miss. Any bind that conflicts with a listener or the ops port is refused by the config validation the node's start runs. The decision of 0683 that nothing needs the override is replaced; its refusal of every other non-loopback bind stands.
