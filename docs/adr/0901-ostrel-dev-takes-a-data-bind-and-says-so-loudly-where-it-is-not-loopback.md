# 0901. ostrel dev takes a data bind and says so loudly where it is not loopback

- Status: Accepted. Amends [0744](0744-ostrel-dev-takes-a-control-bind-and-says-so-loudly-where-it-is-not-loopback.md)
- Date: 2026-12-19

## Context

A dev node refuses every bind that is not loopback, the control port's apart ([ADR 0744](0744-ostrel-dev-takes-a-control-bind-and-says-so-loudly-where-it-is-not-loopback.md)). A test kit of Java, TypeScript or Python starts `ostrel dev` in a container, and a container's published port reaches only a process that listens on the container's own address: a dev node bound to `127.0.0.1:7700` inside a container answers no caller outside it, so no test kit can reach it. The rule in [§5.2](../spec/05-binary-subcommands.md) is a spec default [SD], so a decision may extend it. A dev node has no client authentication by design: whoever reaches its gRPC listener is the client `dev`, or any client id it names, and may call, register and cancel.

## Decision

`ostrel dev --data-bind HOST:PORT` replaces the bind of the node's gRPC Listener, whatever the config file says: the flag wins over the file, so a file whose listener is not loopback is accepted when the flag names a loopback bind. A dev node refuses a gRPC Listener bind that is not loopback unless the flag gave it; the config file alone cannot lift the refusal, and `serve` has no such flag. The flag opens that one Listener: the other Listeners, the ops port and (unless `--control-bind` gave it) the control port stay refused when they are not loopback. A config that holds no gRPC Listener or more than one is refused with a message that names the count, because "the" Listener must be one.

A data bind that is not loopback is an exposure the node announces before it listens, as a control bind is: the banner gains a line that names `--data-bind`, the Listener and the address and says that whoever reaches it is a client of this node with no credentials, and the heading of the addresses names the exposed ports (it says "Listening on loopback only, except the control port and the data port:" when both are exposed). A loopback value changes the address and nothing else. The start of the node checks the loopback rule again on the settings it is given, as it does for the control bind, so settings that carry a non-loopback bind the flag did not give are refused.

The test kits push contracts through the control port, which `--control-bind` already exposes; a test kit passes both flags and publishes both ports.

## Consequences

A test kit can reach a dev node in a container with two flags, and nobody can start a node open to a network without a banner that says so. A shared dev node (a colleague, a container) is one flag. The refusal of every other non-loopback bind stands.

## Alternatives considered

- **`--network host`.** Linux only; Docker Desktop on macOS does not give a container the host's network by default.
- **`ostrel serve` with the memory backend and a generated config.** It loses the permissive user tokens the dev node is for.
- **A flag that binds every Listener at once (`--bind-all`).** It exposes the HTTP Listener and the ops port too, which a test kit does not need.
