# 0386. The structural diff of two revisions is a pure function of their descriptor pools

- Status: Accepted
- Date: 2026-12-14

## Context

The breaking-change checker says what a push may not do; a reader of history also wants to know everything
that differs between two revisions, breaking or not.

## Decision

`ostrel_registry::structural_diff` takes two descriptor pools and a package and returns the messages, fields,
enums, enum values, services, ops and options of that package that one has and the other has not, or has
differently, sorted by element kind, name and change. Elements are matched as a wire peer matches them: a
field by its number in its message, an enum value by its number in its enum, the rest by full name. An element
added or removed with its parent shows once, under the parent. A changed field or op carries a sentence per
aspect that changed (name, type, cardinality, request and response types, streaming). Options of an op or of a
service are compared by their encoding, so the standard options and every Ostrel option count, and are added,
removed or changed as a whole, never field by field. A map's synthetic entry message is not an element.

## Consequences

An option change names the op or service, not the option inside it. Comments and source order are not part of a
descriptor set and never differ.
