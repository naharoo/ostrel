# 0610. A tool is one in-process request of an Admin API route, with that route's role, and every tool call is audited mcp.tool_called with the surface mcp

- Status: Accepted
- Date: 2026-12-17

## Context

Decision 23 gives each tool its route's role, offers `cancel_call` only with `allow_writes` and to an operator, and has every call audited with the surface `mcp`; §29.5 forbids any tool that pushes a contract or shows a payload.

## Decision

A tool is a name, a description of what its answer holds, a schema whose every argument is described, the role of its route and a plan: the method, path, query and body of one request of the Admin API's own router, sent in process with the caller's principal and the surface `mcp` (ADR 0601). So what a tool answers and what refuses it is the route's, and no read has a second home. The thirteen read tools are `list_contracts`, `get_contract`, `diff_revisions`, `check_contract` (a dry run, as `contracts:check`, never a force), `list_ops`, `get_op_policy`, `list_registrations`, `list_calls`, `get_call`, `get_dedup_record` (operator), `list_nodes`, `get_config` (admin) and `list_audit` (admin); no tool is built on `/payload` or on `contracts:push`. `tools/list` offers the caller the tools whose role they hold; `cancel_call` is offered only where `control.mcp.allow_writes` is true and the caller is an operator, and with writes off a call naming it is refused by name (a tool error, never reaching the route). A role a tool lacks (a viewer asking for `get_config`, or for `cancel_call` with writes on) is refused by the route's gate, audited `control.denied` with the surface `mcp`. An argument the tool does not take, a required one that is missing and one of the wrong type are tool errors naming the argument and reach no route. A tool's answer is the route's JSON as text and, for an object, as `structuredContent`; a problem is a tool error `<status>: <detail>`; an unknown tool is a protocol error. Every `tools/call` writes one record `mcp.tool_called` (target: the tool; outcome `accepted` where the route answered, `denied` where it was refused, `unconfirmed` for a write the Backend may have applied; details: the status and the detail of a refusal), with the actor's surface `mcp`, subject and address (a forwarded address only from a trusted peer, as everywhere on the control port).

## Consequences

A write is audited twice, as the route's own record (`call.cancelled`) and the tool call's. Arguments are checked by the tool before any route is asked, which duplicates the route's own checks for the arguments a tool names.

## Amendment (round F1)

A tool the route refuses with any 4xx is audited `outcome=denied` with the route's status as `status` and its text as `detail`, not `accepted`: the record says the call did not do what it was asked. A tool name or an argument name a client gave is cut to 128 bytes with a marker, in the record and in the answer, so that a record is never made as large as a request.
