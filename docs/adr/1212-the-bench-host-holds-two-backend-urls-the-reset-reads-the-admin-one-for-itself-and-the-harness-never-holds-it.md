# 1212. The bench host holds two Backend URLs: the reset reads the admin one for itself, and the harness never holds it

- Status: Accepted. Amended by [1218](1218-the-in-process-benchmarks-are-given-a-keyspace-of-their-own-under-the-runners-rule-and-not-the-nodes.md)
- Date: 2026-12-22

## Context

The environment's cache has users, and the milestone names two: the nodes' (the operations guide's rule over the key prefix) and `bench-admin`, which "may only read `INFO` and scan and unlink keys under the prefix". The remote rig is given one Backend URL (`--backend-url-env`). It reads `INFO` with it around every row, and it hands it to the four benchmarks that run in-process (`claim`, `branches`, `waiters`, `herd`), which open a Backend of their own, create a registry on a prefix of their own (`<--key-prefix><name>-<id>:`, which on the bench environment is `bench-remote:<name>-<id>:`), and run Lua scripts, `PUBLISH` and `SUBSCRIBE` on it. A `bench-admin` restricted to `INFO`, `SCAN` and `UNLINK` cannot run those four, and the nodes' user cannot touch a key under `bench-`. The milestone left the choice to this stage.

## Decision

Three users and the group's switched-off `default`, each with the least that its holder needs, on Valkey ACL strings written in `valkey.tf` and asserted exactly by `tofu test`:

| User | Rule | Held by |
|---|---|---|
| `ostrel-node` | the operations guide's rule over the key prefix: `on ~P* &P* +@read +@write +@scripting +@pubsub +@connection -@dangerous +info +time +config\|get` | the nodes only (a Secrets Manager secret the execution role reads) |
| `bench-admin` | `on ~P* ~bench-* -@all +@connection -@dangerous +info +scan +unlink` | the reset script only, read from Secrets Manager each time it unlinks |
| `bench-runner` | the nodes' rule over `bench-*` only, and without `SCRIPT FLUSH`, `SCRIPT KILL` and every `FUNCTION` command: `on ~bench-* &bench-* +@read +@write +@scripting +@pubsub +@connection -@dangerous -script\|flush -script\|kill -function +info +time +config\|get` | the harness: its `--backend-url-env` |

- **The harness's URL is `bench-runner`'s.** It can read `INFO` (so every row's Valkey CPU and command differences come from it), and it runs the in-process benchmarks on their own keyspace, `bench-remote:`, which is the one thing it can touch ([ADR 1218](1218-the-in-process-benchmarks-are-given-a-keyspace-of-their-own-under-the-runners-rule-and-not-the-nodes.md)). It cannot read or change a key of a node, and cannot reach a registration, a call or a quota of the cluster it measures. What the rules do not enforce is isolation of load: the harness's commands run on the same Valkey primary as the nodes', so the four in-process benchmarks are measured on a Backend that the nodes share, and the record states it. `+@scripting` also grants `SCRIPT FLUSH`, `SCRIPT KILL` and the `FUNCTION` commands, which act on a script cache and a function library the nodes share whatever the key patterns say, so the runner's rule takes those away; `SELECT` is left, because key patterns apply in every database.
- **`bench-admin` is the one user that can remove keys of the nodes**, and the harness never holds it. `+@connection` would give it `CLIENT KILL` and `CLIENT PAUSE`, which `-@dangerous` takes away straight after (INFO is dangerous too, so it is granted after that). `SCAN` has no key pattern of its own: a scan names the keys of the whole keyspace and reads none of their values, so what `bench-admin` can read of another prefix is the names of its keys. the reset script reads its URL itself, puts it in the environment of one `ostrel-bench unlink` process, and drops it. `bench-env`, which prints the harness's inputs for a shell, prints the runner's URL and the client secrets and not the admin URL. The agent's role may read nothing from Secrets Manager at all.
- **The bench host's role reads four secrets**: the two URLs and the two client secrets. It does not read the nodes' URL or the signing keys, which only the task execution role reads.
- **Passwords** are drawn by the project (`random_password`, 40 letters and digits, so that they sit in a URL as they are), and all URLs are `rediss://` with the primary endpoint, which turns TLS on by itself.
- **The default user is disabled**: the user group needs a user named `default`, and it is created `off` with no password.

## Consequences

The prefixes and rules are one place each; `key_prefix` reaches the nodes' rule, the admin's, the node config and the reset's list. A rule ElastiCache refuses (the milestone names the `&P*` channel patterns and `+config|get` as the risk; the subcommand denials `-script|flush`, `-script|kill` and `-function` are a second) fails the first apply, which is the maintainer's to see, and is recorded then. `tofu test` pins the exact strings and cannot show that ElastiCache accepts them or that the commands are in the classes assumed above: both are unverified until the first apply. `bench-runner` is a third credential the milestone did not name; the alternative below is simpler and gives the harness the power to remove a node's keys.

## Alternatives considered

- Giving `bench-admin` the in-process rights as well, so the harness has one URL: the harness (and so a bug in a benchmark) could `UNLINK` under the nodes' prefix while nodes are running, and decision 11's "only `INFO` and scan and unlink" would be false of the one user.
- Giving the harness the nodes' user: the in-process benchmarks write under `bench-`, which that user cannot reach, and it would be able to publish on the nodes' channels.
- A second flag on the harness for the INFO URL: a change to the remote rig's input for no gain; with a runner user the one URL is enough.
