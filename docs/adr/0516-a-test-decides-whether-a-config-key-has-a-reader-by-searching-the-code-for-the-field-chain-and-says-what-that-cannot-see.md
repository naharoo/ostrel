# 0516. A test decides whether a config key has a reader by searching the code for the field chain, and says what that cannot see

- Status: Accepted. Amended by [0528](0528-a-comment-or-a-string-is-not-a-reader-of-a-config-key.md)
- Date: 2026-12-15

## Context

Decision 17 of M6 asks for a test that fails when a listed section has a reader and one that fails when a schema
key has none and is not listed. Whether code reads a key cannot be decided by the compiler.

## Decision

Both tests search the non-test sources of every crate but `ostrel-config`, `ostrel-e2e` and `ostrel-testkit` for
the field chain `parent.field` (the parent as a whole word, a dot, the field as a whole word). The first test
fails for a listed section whose `read_as` chain is found. The second enumerates the keys of the schema down to
the third level by offering each section a key it does not know and reading the keys the error lists, and fails
for a key that is not covered by a listed section and whose chain is not found, unless it is named in a short
table of keys read under another name. Each entry of that table is checked to be read under its own field name by
some receiver, so it cannot stand for a key nothing reads.

## Consequences

- What the search cannot see: a field read through a destructuring pattern, through a variable named other than
  the parent, or handed whole to another crate. Those appear in the second test as unread keys and are added to
  the table once someone has checked the reader; the first test then does not see such a reader of a listed
  section until the section is built and its test fails on the field it reads.
- A field that shares its name with another field read elsewhere is found by the table's check although it may
  be unread, which is why the table is short and reviewed.
