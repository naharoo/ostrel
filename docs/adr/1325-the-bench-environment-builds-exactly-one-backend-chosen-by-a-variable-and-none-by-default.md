# 1325. The bench environment builds exactly one Backend, chosen by a variable, and none by default

- Status: Accepted
- Date: 2026-12-25

## Context

Decision 32 of [M12](https://github.com/naharoo/ostrel/blob/b6fb74620/docs/milestones/M12.md) gives the bench environment an optional RDS for PostgreSQL and says Valkey
and RDS are each optional by a variable, but not what a plan with both, or with neither, means. The nodes read one
`backend` section; the environment exists to measure one Backend at a time; and everything in it is paid for by the
hour whether or not it runs.

## Decision

Two booleans, `valkey_enabled` and `rds_enabled`, both defaulting to `false`. A plan must set exactly one: a
precondition on the node task definition refuses both and neither, because the nodes serve one Backend and a plan must
say which. Nothing Backend-shaped exists by default, so nothing is built (or billed) that was not asked for. The node
config, the three Backend URL secrets, the bench host's environment and the reset's steps all follow the one enabled
Backend; the six secrets keep their names on either, so the host's scripts read the same secret names whichever
Backend a cell runs.

RDS needs one extra piece Valkey does not: its subnet group must span two zones even for a single-AZ instance, so
`rds_second_availability_zone_id` names a second zone that holds an empty subnet, and the instance itself stays in the
hot path's zone.

## Consequences

The maintainer sets `valkey_enabled = true` for the four Valkey cells and `rds_enabled = true` for the RDS cells; a
`terraform.tfvars` that names neither fails loudly instead of quietly building last cell's cache. The mocked tests
assert each shape with the other Backend absent.

## Alternatives considered

Valkey on by default (the pre-M12 shape): a forgotten variable would silently build and bill a cache under an RDS
cell. Allowing both at once: the nodes would still serve one, and the other would only cost money.
