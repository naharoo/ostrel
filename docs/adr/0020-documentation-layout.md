# 0020. Documentation layout

- Status: Accepted. Amended by [1102](1102-docs-milestones-is-not-deleted-when-the-roadmap-is-delivered-because-accepted-adrs-cite-its-files.md): the clause that deletes `docs/milestones/` is set aside
- Date: 2026-12-03

## Context

The repository started with a single large `SPEC.md` and a `DECISIONS.md` ledger at the root. Implementing agents load documentation into limited context windows, so one huge file is costly, and a flat ledger cannot record later decisions with their context and consequences. The documentation needs a stable layout that humans and agents can navigate and cross-reference.

## Decision

- All documentation lives under `docs/`, except three root files: `README.md`, `AGENTS.md` and `CLAUDE.md` (a symlink to `AGENTS.md`).
- The spec is split into `docs/spec/NN-topic.md`, one file per top-level section; appendices are `a-….md` to `f-….md`. `docs/spec/README.md` is the index. Section numbers (§) are preserved in headings so cross-references such as [§13.5](../spec/13-retries-redelivery.md) stay greppable.
- `docs/GLOSSARY.md` is the canonical ubiquitous language, extracted from the former spec [§2](../spec/02-glossary.md); the spec's [§2](../spec/02-glossary.md) is now a pointer to it.
- The `DECISIONS.md` ledger is retired and migrated into founding ADRs [0001](0001-product-scope.md)–[0019](0019-milestones.md) with the ledger numbers L1–L138 preserved. All later product and implementation decisions are ADRs in `docs/adr/`.
- Other living documents: `docs/ARCHITECTURE.md`, `docs/TESTING.md`, `docs/CODESTYLE.md`, `docs/architecture/dependency-rules.toml`, and `docs/milestones/` (transient; removed once the roadmap is delivered).
- `AGENTS.md` stays lean because it is loaded into every agent and subagent context. It points into `docs/` and contains only permanent rules; roadmap or milestone content is limited to one removable pointer line.

## Consequences

- Agents load only the spec sections they need, keeping context small.
- Spec cross-references keep working after the split because § numbers are unchanged.
- Ledger numbers remain valid identifiers in the spec (for example "L67") and resolve to a founding ADR.
- Decisions now need an ADR rather than a one-line ledger entry, which costs a little more writing but records the reasoning.
- `docs/milestones/` must be deleted at the end of the roadmap, and `AGENTS.md` must be edited to drop its pointer line.
