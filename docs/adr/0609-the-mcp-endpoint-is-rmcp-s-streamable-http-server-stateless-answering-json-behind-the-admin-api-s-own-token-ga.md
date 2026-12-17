# 0609. The MCP endpoint is rmcp's Streamable HTTP server, stateless, answering JSON, behind the Admin API's own token gate

- Status: Accepted
- Date: 2026-12-17

## Context

Decision 5 names `rmcp` for MCP and asks for the revision it negotiates to be recorded; decision 23 gives the endpoint the Admin API's bearer tokens and roles. §29.5 asks for the Streamable HTTP transport at `/mcp` on the control port.

## Decision

`rmcp` 3.15.0 with `default-features = false` and the features `server` and `transport-streamable-http-server`, added once to `[workspace.dependencies]` and used by `ostrel-control` alone (Apache-2.0; `cargo deny check` passes). `POST /mcp` is `StreamableHttpService` with `legacy_session_mode: false` and `json_response: true`, a `NeverSessionManager` and no keep-alive: every request is answered alone, as one JSON body, and no session or server-initiated stream exists, so any node of the cluster answers any request. The revision negotiated is the client's own among the ones `rmcp` 3.15.0 knows (an `initialize` naming `2025-06-18` is answered with it); a request that names no revision at all (a `tools/list` with no `MCP-Protocol-Version`) is served too. The service sits behind a handler that authenticates the bearer token with the Admin API's own gate (`Gate`, shared with the Admin API's routes, so a token is verified, counted as refused, rate limited and audited by the same code) and puts the caller on the request, where the tools read it from the `http::request::Parts` `rmcp` hands them. The `Host` header is checked by `rmcp` against the hosts the node answers to; the response is never cached (`Cache-Control: no-store`). The tools are written by hand over `ServerHandler`, not with the `#[tool]` macros, because the list a caller is offered depends on their role and on `control.mcp.allow_writes`.

## Consequences

One more dependency tree (`schemars`, `sse-stream`, `uuid`, `rand` among them). The tests speak JSON-RPC over the router and do not use `rmcp`'s client; the acceptance scenario of stage 8 does, so a change of `rmcp`'s wire behaviour is seen by a client of its own.

## Amendment (round F1)

The endpoint takes a request body of at most 16 MiB and 64 KiB (the largest body the Admin API takes, a contract, and the JSON-RPC envelope round it), set explicitly instead of rmcp's default of 4 MiB; a larger body is answered 413. rmcp runs a stateless handler in a task its client's disconnect does not cancel, which is why a call whose client went away still ends with its record (a test holds the race open).
