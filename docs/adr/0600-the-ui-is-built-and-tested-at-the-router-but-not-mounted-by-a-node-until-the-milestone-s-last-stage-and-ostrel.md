# 0600. The UI is built and tested at the router but not mounted by a node until the milestone's last stage, and `ostrel dev` keeps refusing a non-loopback bind

- Status: Accepted. Amended by [0606](0606-the-ui-is-mounted-by-a-node-where-control-ui-enabled-is-true-whose-default-stays-false-until-the-last-stage.md)
- Date: 2026-12-17

## Context

Decision 6 flips `control.ui.enabled` to `true` and removes the UI's keys from the inert sections only in the last stage of the package, and the inert-sections test fails the day code reads one of them.

## Decision

`ostrel_control::ui::router` takes the parts a node would give it (its control auth, a session key, how people come by a session, the cluster's name, a clock, the audit log, the source of requests) and is tested whole against the fake issuer, but no node reads `control.ui`, `control.session`, `control.public_url` or `auth.control.ui` yet, and no node mounts the router; those keys stay inert. `ostrel dev` already refuses a bind that is not loopback, which bounds who reaches its login-less UI; the `--control-bind` override of decision 35 is not built.

## Consequences

Until the last stage the UI cannot be reached on a running node. The reading of the keys, `config check`'s refusals and the mount are one change.
