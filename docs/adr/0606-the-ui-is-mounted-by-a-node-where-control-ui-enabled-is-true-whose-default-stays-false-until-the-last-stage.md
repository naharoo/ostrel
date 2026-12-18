# 0606. The UI is mounted by a node where `control.ui.enabled` is true, whose default stays false until the last stage

- Status: Accepted. Its default is amended by [0678](0678-the-ui-is-on-by-default-and-config-check-refuses-a-node-that-serves-it-without-the-keys-it-needs.md). Amends [0600](0600-the-ui-is-built-and-tested-at-the-router-but-not-mounted-by-a-node-until-the-milestone-s-last-stage-and-ostrel.md)
- Date: 2026-12-17

## Context

[ADR 0600](0600-the-ui-is-built-and-tested-at-the-router-but-not-mounted-by-a-node-until-the-milestone-s-last-stage-and-ostrel.md) left the UI unmounted until the last stage. The browser tests of the pages need a node that serves it, and keeping the router out of every node while testing it in a browser would make a test composition that no node has.

## Decision

A node mounts the UI's router on its control port when `control.ui.enabled` is true; the default is still false, so no node serves a UI unless its file asks, and `ostrel dev` asks (it serves the UI with no sign-in, for the loopback hosts of the control port it bound). A node of a cluster reads `control.public_url`, `auth.control.ui` and the key of `control.session` and refuses to start naming the one that is missing or unusable; a dev node reads none of them. `control.public_url`, `control.ui`, `control.session` and `auth.control.ui` have a reader and leave the list of inert sections. What stays for the last stage is the default `true`, `config check`'s refusals of a node that asks a token and serves the UI without the keys, the examples and the guide. A dev node needs no `control.public_url`: the structural check asks for it only of a node that has people sign in.

## Consequences

A node that sets `control.ui.enabled: true` serves the UI as of this change. The UI of a node of a cluster is not exercised end to end in a browser here, only its handlers against the fake issuer.
