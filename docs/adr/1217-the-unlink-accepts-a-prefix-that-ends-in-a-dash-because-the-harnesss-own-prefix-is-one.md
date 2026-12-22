# 1217. The unlink accepts a prefix that ends in a dash, because the harness's own prefix is one

- Status: Accepted. Amends [1211](1211-the-reset-unlinks-by-the-harnesss-unlink-command-once-for-each-prefix-and-the-address-of-every-node-changes.md)
- Date: 2026-12-22

## Context

[ADR 1211](1211-the-reset-unlinks-by-the-harnesss-unlink-command-once-for-each-prefix-and-the-address-of-every-node-changes.md) has the reset call `ostrel-bench unlink` once for each of the nodes' prefix (`ostrel:`) and `bench-`, the prefix under which the in-process benchmarks open a keyspace of their own (`bench-<name>-<n>:` on the local rig, `bench-remote:<name>-<n>:` on the bench environment). `prefix_unlink::unlink_prefix`, which the subcommand has as its body, refused every prefix that did not end in `:`, so the second call of every reset would have ended with `UndelimitedPrefix` and left the service at zero tasks. The reset script already accepts a prefix that ends in `:` or `-`, and refuses any other.

## Decision

`unlink_prefix` accepts a prefix that ends in `:` or `-` and refuses every other, an empty one first. The `-` that ends `bench-` is the delimiter of a family of keyspaces, all of which the reset means to clear; a prefix that ends in neither is still a prefix of other prefixes by accident, which is what the refusal exists for. The error reads "the key prefix `<prefix>` does not end in `:` or `-`: it would also unlink the keys of every prefix that begins with it".

`ostrel-bench unlink` takes each of its two flags once, in either order, and reads the Backend's url from the environment variable the first one names. It refuses, with status 1 and one line on stderr beginning `bench failed: `, an argument it does not know, a flag with no value, a flag given twice, a flag not given, a variable that is unset or empty, and whatever `unlink_prefix` refuses. On success it prints `unlinked <n> keys under `<prefix>``.

## Consequences

A reset can unlink both prefixes. The `--key-prefix` of the remote rig is the harness's keyspace under `bench-` and not the nodes' ([ADR 1218](1218-the-in-process-benchmarks-are-given-a-keyspace-of-their-own-under-the-runners-rule-and-not-the-nodes.md)), and keeps its rule that it ends in `:`; the nodes' keys and the harness's can still never be one set: the script refuses a node prefix that begins with `bench-`, and so does the project. ADR 1211's remark that the subcommand is not in its change is overtaken by this one.
