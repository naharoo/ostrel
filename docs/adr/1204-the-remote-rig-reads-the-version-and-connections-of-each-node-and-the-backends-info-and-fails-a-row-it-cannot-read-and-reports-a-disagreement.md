# 1204. The remote rig reads the version and connections of each node and the Backend's INFO, fails a row it cannot read, and reports a disagreement

- Status: Accepted
- Date: 2026-12-22

## Context

Decisions 14, 36 and 40 ask the remote rig to refuse a node outside the SDK's support window, to take the Backend's CPU and commands from `INFO` around each row, and to check the connections it holds against each node's `/metrics`.

## Decision

1. **The announced version** is the `version` label of `ostrel_build_info` in a node's `/metrics`. The SDK's version is the harness's own, the workspace version. With the node's minor `M` and the SDK's minor `S` of the same major, `S` at least `M - 4` is supported, at least `M - 6` is deprecated and still served (the rig says so, and runs), and anything below is refused, as is another major. A node whose `/metrics` carry no version, or one that is not `major.minor.patch` (a pre-release or build suffix allowed), is refused too. Every error names the node and both versions. An SDK newer than the node is inside the window, as the support rule words it.
2. **The Backend's `INFO`** is read as the report of every section before and after each row. A report without the `CPU` or `Commandstats` section, with a line that does not parse, or whose counters went backwards (a restarted Backend) fails the row with the reason; no row is told with a zero for a Backend that could not be read.
3. **The connections check** compares, for each node, the connections the harness holds on it with the increase of `ostrel_connections{listener}` between before the connections were opened and with them held. Every node gets a line that says `agree` or `DISAGREE` with the direction and the difference, and a closing line over the nodes. A disagreement is printed in the report, never turned into a pass, and is not an error of the run: the figure is still told, with the disagreement beside it.

## Consequences

An old node fails the run before any figure is taken. A figure on a Backend whose `INFO` the user may not read (ElastiCache refuses `CONFIG` but allows `INFO`) is told, and one it cannot read is not. The check of the connections is only as good as the gauge: connections the Responders and the harness's other callers hold are in `before`, and so are taken out by the difference.

## Amendment

Decision 2 stands as "each row": the Backend's `INFO` is read around the timed section of each row, or of the one section that yields several rows, and told beside it; a window that cannot be read fails ([ADR 1210](1210-a-figure-of-the-remote-rig-is-attached-to-the-section-that-gave-it-divided-only-among-the-nodes-that-served-it-and-a-reading-that-cannot-be-taken-fails.md)). The version check is repeated after every reset.
