# 1211. The reset unlinks by the harness's `unlink` command, once for each prefix, and the address of every node changes

- Status: Accepted. Amended by [1217](1217-the-unlink-accepts-a-prefix-that-ends-in-a-dash-because-the-harnesss-own-prefix-is-one.md)
- Date: 2026-12-22

## Context

The remote rig runs one reset command before each benchmark and waits for every node to answer ready ([1203](1203-the-reset-command-runs-once-before-each-benchmark-and-a-node-that-is-not-ready-after-it-is-named.md)). The environment provides that command as a script on the bench host. A reset has to take the service to zero tasks, remove every key the nodes and the harness left in the Backend, run the migrate task and bring the service back, and it must fail loudly at the first step that does not work: a Backend that was not emptied gives the next benchmark figures that belong to the last.

The harness holds the unlink of the reset as `prefix_unlink::unlink_prefix` (a `SCAN` of the prefix as a pattern, an `UNLINK` of each page, and a refusal of an empty prefix and of any key that does not begin with the prefix as written). Nothing called it, and [DEFERRED.md](../DEFERRED.md) proposed `ostrel-bench unlink --backend-url-env <name> --key-prefix <prefix>` for the script to call. The script could instead use `valkey-cli` on the host, which would duplicate the unlink with a second implementation that has no test beside the harness's.

Two sets of keys exist. The nodes write under `backend.redis.key_prefix` (`ostrel:` by default). The in-process benchmarks (`claim`, `branches`, `waiters`, `herd`) open a Backend of their own on a prefix of the form `bench-<name>-<id>:`, which is not under the nodes' prefix.

## Decision

- **The reset script calls the harness.** The command is `ostrel-bench unlink --backend-url-env <name> --key-prefix <prefix>`: it reads the Backend URL from the environment variable `<name>` (a URL is never an argument, so it never shows in a process list), unlinks every key under `<prefix>` and none outside it, prints how many it unlinked, and ends non-zero on an empty prefix, an unreadable URL or any refusal of the Backend. Its body is `unlink_prefix`. The script runs it once for each prefix of `BENCH_UNLINK_PREFIXES`, which is the nodes' prefix and `bench-` in that order, so a benchmark that wrote under either starts from nothing.
- **What was agreed is the command line; the subcommand itself is not in this change.** `crates/ostrel-bench` is another work package's tree, so the subcommand and its end-to-end test (a Redis holding keys of both prefixes and keys of neither; only the named prefix gone) are named in `DEFERRED.md` for the stage that owns the crate. Until it exists the script's test uses a stand-in with the same command line, and the reset on a real host cannot unlink.
- **The script refuses what would unlink more than it names.** `reset` and `unlink` end with status 1, before any ECS or Secrets Manager call, when the list of prefixes is empty or holds a prefix with a character other than letters, digits, `.`, `_`, `-` and `:`, or one that does not end in `:` or `-`. A glob character is therefore never reached. The variable `key_prefix` of the project is validated the same way, and a prefix that begins with `bench-` is refused, so the nodes' keys and the harness's can never be one set.
- **The order is fixed and every step is checked**: the tasks of the service read first, the service to zero and stable, each task that was read waited for by name until it stopped (a hundred to a call; the default listing shows only tasks whose desired status is RUNNING, so a task still draining after `update-service` is invisible to it, and a check that an empty list follows proves nothing), the admin URL read from Secrets Manager, each prefix unlinked, the migrate task run and its container's exit code read (a task that did not start, or ended with anything but 0, fails), the service back to its count and stable. A failed step ends the script; the nodes stay as that step left them, and the next command is the maintainer's or the agent's.
- **The addresses change.** Every task of a restarted service is a new task on a new network interface, so each node has a new address after a reset, and Cloud Map answers the service's name with the new addresses (the record's TTL is 5 s). Whatever resolved the name before a reset resolves it again and connects again; the remote rig does so after each reset, checks each node's version again and waits for `/readyz`. Nothing may hold an address across a reset.

## Consequences

The unlink is one implementation with one test, and the script is a sequence of calls that its own test pins against a stand-in `aws` and a stand-in harness. The reset costs about a minute (the stop's 45 s drain, the migrate, the start), as the milestone expects. A reset cannot remove a key outside the two prefixes, and a user that could (see [1212](1212-the-bench-host-holds-two-backend-urls-the-reset-reads-the-admin-one-for-itself-and-the-harness-never-holds-it.md)) is not the one the harness runs with.

## Alternatives considered

- `valkey-cli --scan | xargs UNLINK` on the host: a second unlink, untested, which needs a package whose name and TLS support depend on the AMI.
- One prefix per invocation with the script naming only the nodes': leaves the in-process benchmarks' keys to accumulate in a Backend that a short-lived environment never empties.
- A `FLUSHDB` as `bench-admin`: refused by the nodes' ACL on purpose, and a flush is not "no key outside the prefix".
