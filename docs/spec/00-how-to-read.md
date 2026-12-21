# 0. How to read this document

## 0.1 Normative language

The key words **MUST**, **MUST NOT**, **REQUIRED**, **SHALL**, **SHOULD**, **SHOULD NOT**, **MAY** and **OPTIONAL** are used as described in RFC 2119 / RFC 8174.

## 0.2 Provenance markers

Every requirement in this spec either comes from an explicit product decision or is a default chosen by the spec author to make the design complete. The latter are marked:

- **[SD]** — *Spec Default.* Not explicitly decided by the product owner; chosen to make the spec implementable. Implement as written, but these are the first candidates for change. All [SD] items are also indexed in [§33](33-defaults-and-decisions.md).

Unmarked requirements are product decisions and MUST NOT be changed without product-owner approval. Product decisions are recorded as Architecture Decision Records in [`docs/adr/`](../adr/README.md). References of the form **L*n*** (e.g. L67, L32/L33) are immutable identifiers of decisions in the founding ADRs 0001–0019; later decisions are cited by ADR.

## 0.3 Instructions for implementing agents

1. The milestones of [§31](31-milestones.md) are delivered; their work packages are kept in [`docs/milestones/`](../milestones/README.md) as an archive. A change to what is built is made against the spec and the ADRs, and what is left out on purpose is in [`docs/DEFERRED.md`](../DEFERRED.md).
2. All code is written test-first ([`docs/TESTING.md`](../TESTING.md)). The **Backend conformance suite** ([§19.6](19-backend-abstraction.md)) is the executable specification for backend behaviour: write the conformance tests for a backend method before implementing the method.
3. When this spec is silent or ambiguous, choose the option that (a) never weakens a delivery, safety or security guarantee stated here, (b) keeps the backend trait semantic and atomic, and (c) is the simplest. Record the choice as an ADR in `docs/adr/NNNN-title.md` (see [`docs/adr/README.md`](../adr/README.md)).
4. Never interpret CEL, retry rules, or timeouts inside a backend adapter ([§19.1](19-backend-abstraction.md) rule 2).
5. Names in this spec (crate names, proto packages, message names, config keys, metric names, HTTP paths, outcome codes, registry rule codes, conformance test codes) are normative. Do not rename them.
6. Use the terms of [`docs/GLOSSARY.md`](../GLOSSARY.md) everywhere; it is the canonical ubiquitous language.
7. Crate boundaries and allowed dependencies are defined in [`docs/ARCHITECTURE.md`](../ARCHITECTURE.md) and enforced by `just arch`.

## 0.4 Document map

The spec is split into one file per top-level section; the index with links is [`README.md`](README.md). Section numbers (§) are stable and appear in every heading, so a reference such as [§13.5](13-retries-redelivery.md) is found with `grep -rn "^#.* 13.5 " docs/spec`.
