# 0515. The config a node accepts and does nothing with is one list in the config crate, and a node says so once for each section its file sets

- Status: Accepted
- Date: 2026-12-15

## Context

The schema accepts sections nothing reads yet (`control.session`, `control.mcp`, `control.ui`,
`control.public_url`, `auth.control.ui`, the key providers and DEK settings of payload encryption). An operator
who sets one gets no sign that it does nothing.

## Decision

`ostrel-config` holds one list, `INERT_SECTIONS`: for each entry the section as the file writes it, the field a
reader goes through, and what it means for the section to be set. A section is set when it differs from what a
file without it gets, so a file that writes a section's defaults out warns nothing and a default alone warns
nothing. `ostrel config check` gives one warning for each set section (`<section>: SECTION_INERT: this release
accepts the section and does nothing with it`, after the quota warnings, in the order of the list) and a starting
node logs one line at `warn` with the section as a field. `crypto.payload_encryption.provider` is not listed: the
semantic rule on `forward_token` reads it. An entry leaves the list in the change that builds what reads it.

## Consequences

- A file that sets `control.mcp.enabled: true` (the default) is not told, because it equals the default.
- The node-level call that logs at start is one line in the start sequence; the function it calls is tested, and
  the warnings of `config check` are tested through `CheckedConfig`.
