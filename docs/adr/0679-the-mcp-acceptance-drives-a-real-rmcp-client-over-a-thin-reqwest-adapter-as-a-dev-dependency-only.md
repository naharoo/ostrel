# 0679. The MCP acceptance drives a real rmcp client over a thin reqwest adapter, as a dev-dependency only

- Status: Accepted
- Date: 2026-12-17

## Context

Acceptance clause 6 asks for a real MCP client. rmcp's own `reqwest` feature pulls reqwest 0.13 and a licence (CDLA) that `cargo deny` refuses.

## Decision

`ostrel-e2e` takes `rmcp` (features `client`, `transport-streamable-http-client`), `http` and `sse-stream` as dev-dependencies, and implements rmcp's streamable-HTTP client trait over the reqwest the workspace already has (`tests/e2e/mcp_client.rs`). Nothing of it reaches a shipped crate.

## Consequences

Three dev-dependencies are new and listed in the pull request for the maintainer. The adapter is stateless, as the server is: it opens no stream and ends no session.
