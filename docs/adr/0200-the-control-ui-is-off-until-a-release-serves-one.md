# 0200. The control UI is off until a release serves one

- Status: Accepted
- Date: 2026-12-09

## Context

`control.ui.enabled` is a key of [§7](../spec/07-configuration.md) whose default was `true`, and an enabled UI makes `control.public_url` required. The release serves no UI, so every config of every fixture, example and operator had to set `ui.enabled: false` to pass `config check`, and a config that said nothing of the UI was refused for a feature nothing implements.

## Decision

`control.ui.enabled` defaults to `false`. The spec's default changes from `true` to `false`; the milestone that serves a UI sets the default back to `true`. `control.public_url` stays required when the UI is enabled, and is validated as an absolute `http://` or `https://` URL whenever it is set.

## Consequences

A config that omits `control` is valid without a `public_url`. No fixture of the tree sets `ui.enabled: false` any more; the tests of the key set it to what they test. A deployment that wants the UI after it exists turns it on and names `public_url`.
