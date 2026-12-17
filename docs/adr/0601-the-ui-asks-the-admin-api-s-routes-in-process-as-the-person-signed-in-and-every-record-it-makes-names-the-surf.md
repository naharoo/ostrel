# 0601. The UI asks the Admin API's routes in process, as the person signed in, and every record it makes names the surface ui

- Status: Accepted
- Date: 2026-12-17

## Context

Decision 20 has the UI read and act through the use cases and the answer types of the Admin API, never over HTTP to itself, and the standing rules want every UI action audited with the surface `ui`. The Admin API's handlers take a `Request` and a gate that wants a bearer token.

## Decision

The UI holds the Admin API's own router. A page or an action sends it a request in process (`tower`'s `oneshot`, no socket) carrying `InProcess`, a request extension that holds the person's principal and the source of their request and that only code of this process can put there: a header cannot forge it, and a request that came over the wire never has it. The route's gate passes a request that carries it as that person, still asks the role the route declares (a refusal is audited `control.denied`), and its audit records take the surface `ui` instead of `admin_api`. The answer is the route's own JSON or problem, so what a page shows is what the route allows and no UI read has a second home. A role is also checked by the UI before it asks, so that a refusal reads the page's own forbidden state and the route is never reached.

## Consequences

A change to a route's answer reaches its page without a second change; a page reads JSON members by name, so a renamed member empties a cell and a test of the page fails. The router and the UI are built together at start. `tower` becomes a dependency of `ostrel-control` (it was a dev-dependency, and is in the workspace already).
