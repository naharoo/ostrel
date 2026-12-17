# 0599. The `.proto` text of a revision is printed from its descriptors by a renderer of the registry

- Status: Accepted. Amends [0388](0388-the-proto-text-of-a-revision-is-left-out-until-a-renderer-is-chosen.md)
- Date: 2026-12-17

## Context

[ADR 0388](0388-the-proto-text-of-a-revision-is-left-out-until-a-renderer-is-chosen.md) left the text out until a renderer was chosen; no crate prints a descriptor pool that has options back as source.

## Decision

`ostrel_registry::render` prints a file of a pool (`render_file`) and the file or files that declare a package (`render_package`). It prints the syntax, the package, the imports (public and weak), the options (including those of an extension, as message literals in text format), messages with their fields, oneofs, maps, `optional`, reserved ranges and names, nested messages and enums, enums, and services with streaming rpcs. A type is named by its path in the package, and in full with a leading dot where it is of another package or an enclosing message declares the name its path starts with. Comments are not kept. A default value, a group and extensions are refused by name (`RenderError::Unsupported`), and the detail routes then leave `proto` out. The tests print every example contract and its next revision, compile what was printed with `protox` and require an equal descriptor.

## Consequences

The text shown is the descriptors' and not the author's: it has no comments and its nested types follow its fields. A contract that uses a proto2 default has no `proto` member until the printer learns it.
