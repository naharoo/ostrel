# 0517. The default of control.ui.enabled stays false until the UI is served, and the sentence that makes it true moves to M7

- Status: Accepted
- Date: 2026-12-15

## Context

The milestone spec said the default of `control.ui.enabled` is made true in M6, but the UI is M7. With `true`,
every config without `control.public_url` fails `config check` for a page that does not exist.

## Decision

The default stays `false`. `docs/spec/31-milestones.md` moves that one clause from the scope of M6 to the scope of
M7 and changes nothing else; the default of `audit.store_in_backend` is true and a test pins it. Both defaults are
pinned by tests of the config crate.

## Consequences

- The maintainer approved this move in the plan of M6 (decision 1); it is listed in the milestone document under
  what is for the maintainer.
