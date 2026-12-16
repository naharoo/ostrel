# 0528. A comment or a string is not a reader of a config key

- Status: Accepted. Amends [0516](0516-a-test-decides-whether-a-config-key-has-a-reader-by-searching-the-code-for-the-field-chain-and-says-what-that-cannot-see.md)
- Date: 2026-12-15

## Context

[0516](0516-a-test-decides-whether-a-config-key-has-a-reader-by-searching-the-code-for-the-field-chain-and-says-what-that-cannot-see.md)
searched the source text for `parent.field`. Doc comments, line comments and string literals match as readers:
`node.stream_drain_grace` appears in two doc comments of the drain, so deleting its only real reader left the test
green. Error messages that name a key (`"auth.client.token_ttl must be ..."`) hid keys no code read under that
chain.

## Decision

Before it searches, the test blanks every comment (line, doc and nested block) and the text of every string literal
(plain and raw), keeping the code and its character literals. The keys that other readers read under another name,
which comments and messages had been hiding, joined the short table of keys read under another name; the table's
own check still shows each is read under its field name.

## Consequences

- Deleting the only reader of `node.stream_drain_grace` makes the test fail, and it names the key.
- A key used only inside a macro that stringifies its arguments is not seen, which adds to what 0516 says the
  search cannot see.
