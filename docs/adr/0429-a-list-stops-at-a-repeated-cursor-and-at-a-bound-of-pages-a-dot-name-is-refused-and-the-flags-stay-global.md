# 0429. A list stops at a repeated cursor and at a bound of pages, a dot name is refused, and the flags stay global

- Status: Accepted. Amends [0414](0414-the-contract-subcommands-take-the-specs-names-and-share-one-control-client-and-one-token-source.md)
- Date: 2026-12-15

## Context

[ADR 0414](0414-the-contract-subcommands-take-the-specs-names-and-share-one-control-client-and-one-token-source.md)
gave `ostrel ctl` its commands. A list followed `next` for as long as the control plane gave one and collected
every page in memory, so a control plane that handed back the same cursor, or cursors that cycle, made it loop
and grow without bound. A name of `.` or `..` built a path the URL parser resolves to another route, and
percent-encoding does not help because the parser also treats `%2e%2e` as a dot segment. `--server` and
`--insecure-http` are global flags, which §29.4.1 called "a global flag of the binary" without saying that
commands that open no control connection ignore them.

## Decision

- A list that follows its cursors stops with an error naming the cursor when a page's `next` equals the cursor
  that asked for it, and with an error after 10,000 pages. An empty page with a cursor is not a stop: the audit
  listing legitimately returns one.
- A name of exactly `.` or `..` is refused as a path argument before any request. A name that only contains dots
  among other characters is a name.
- `--server` and `--insecure-http` stay global flags, and §29.4.1 says that a subcommand that opens no control
  connection (`serve`, `dev`, `logout` and the rest) ignores them.

## Consequences

- A hostile or broken control plane cannot make `ctl … list` run for ever; the largest list is 10,000 pages of
  at most 500 items.
- A deletion of `..` can no longer be sent to the root of the API.
