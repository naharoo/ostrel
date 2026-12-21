# 1057. The link check walks the tree, resolves anchors with GitHub's slugs and exempts two placeholder targets by their exact form

- Status: Accepted. Amended by [1058](1058-the-link-check-reads-inline-links-outside-code-with-a-placeholder-exempt-only-in-the-adr-template-and-github-s-heading-slugs.md) and [1059](1059-a-link-resolves-only-to-an-entry-the-walk-read-compared-exactly-so-the-gate-gives-one-verdict-on-every-platform.md)
- Date: 2026-12-21

## Context

`cargo xtask links` ([spec §4.1](../spec/04-repository-crates-build.md), [ADR 0020](0020-documentation-layout.md)) resolves every intra-repository link of the Markdown files, and `just ready` runs it. The documentation holds two kinds of link-shaped text that must not count: the `[NNNN](…)` of the ADR index legend (four occurrences) and the `[NNNN](NNNN-title.md)` of the ADR template (two), which stand for "a link goes here". A checker that counts them is one nobody can leave on. The dev container, in which the gate runs, cannot reach the worktree's git directory, so `git ls-files` is unavailable there.

## Decision

- **Files.** Every `.md` file under the repository root, found by walking the tree. The directories the repository ignores are skipped by name: `target`, `dist`, `coverage`, `capture` and `.brief` at the root; `.git`, `node_modules`, `build`, `.gradle`, `.venv` and `__pycache__` at any depth. Symbolic links are not followed.
- **What is a link.** An inline link or image (square-bracketed text followed by a parenthesised target) with a plain, `<angle-bracketed>` or titled target and balanced parentheses. Reference-style links, autolinks and bare code spans are out of scope. A target with a URI scheme (`https:`, `http:`, `mailto:`, …) is external and out of scope.
- **Fenced code blocks do not count.** A link inside a fence is an example of one, as the ADR format section is, and a fenced heading is not an anchor. A fence closes with its own character in at least its own length; one left open runs to the end of the file. Inline code spans are not stripped: a link written inside backticks is counted, which is how the legend's placeholders are seen at all.
- **Resolution.** A target is resolved against the directory of the file that writes it (a leading `/` against the root), percent-escapes decoded, the query dropped. It must name a Markdown file found by the walk or a path that exists (a file or a directory); a path that climbs out of the root is a violation of its own kind. An anchor is checked only against a Markdown file the walk found, and compared without regard to case; an anchor on any other file (`lib.rs#L10`) is not read.
- **Anchors follow GitHub's slugs, for ATX headings.** The heading's text with links reduced to their text and `*` and `` ` `` removed, lowercased, everything but letters, digits, `-`, `_` and spaces dropped, each space a hyphen (so `Rules & Duties` is `rules--duties`); the second and later headings of one slug take `-1`, `-2`. Setext headings and HTML `name` anchors are not read. A link to one of them is reported, and is repaired by writing the heading as an ATX line.
- **Placeholders are recognised by their exact form.** A target equal to `…` or to `NNNN-title.md` is not a link. The two forms are a constant of the checker, so a third placeholder is a change to code a reviewer reads, and a per-file opt-out, which would let any file grow unchecked, is not offered. `NNNN-title.md#x`, `docs/NNNN-title.md` and `...` are links, and are checked.

## Consequences

`just ready` fails on a link that names a file or heading which does not exist, and the eight such links the register held are repaired in the same branch. The check reads about 900 files in well under a second. An untracked Markdown file in the tree is checked as well, which a developer sees as a failure at their own desk and not in CI. A tracked file under a directory named `build` or `.venv` is not checked, the price of not asking git. A heading whose slug GitHub computes differently from this rule (an exotic Unicode category, say) is reported, and the rule is then corrected here.
