# 0465. The parent of an admission span is exported as remote, and the parent of a call span as local

- Status: Accepted. Amends [0453](0453-span-events-links-and-status-are-converted-as-the-opentelemetry-data-model-does.md)
- Date: 2026-12-15

## Context

ADR 0453 exported every span's parent as not remote because "the span does not say whether its parent is the caller's".
The OTLP conversion then sets the flag that says the parent is known, with `is_remote` clear, so the node stated that
the admission span's parent is local. Backends that find service-entry spans by `is_remote` misclassify it.

## Decision

A `Server` span that has a parent is exported with a remote parent: the admission span's parent is always the span the
caller's `traceparent` names. Every other parent is exported as local. What cannot be told apart is the call span: its
parent is the caller's span when the caller named the trace, which is remote, and the node's own admission span when
the node started the trace, and the finished span does not say which. It is exported as local; its trace is the
caller's in the first case, and the admission span, which has a remote parent, is in it either way.

## Consequences

The service-entry span of a trace is marked as one. The call span of a caller-named trace says its parent is local,
which a viewer that draws the tree is not misled by, since both spans are in it.
