# 0082. The binary: its subcommands, what a node does to start and to stop, and what it refuses

- Status: Accepted. Amended by [0092](0092-contract-answers-config-check-no-secrets-and-the-reach-of-the-dev-scan.md), [0414](0414-the-contract-subcommands-take-the-specs-names-and-share-one-control-client-and-one-token-source.md)
- Date: 2026-12-04

## Context

[§5](../spec/05-binary-subcommands.md) names the binary's subcommands and
[§6](../spec/06-deployment-runtime.md) the ports, probes, startup sequence and drain of a node. The
composition root is the only crate that names concrete adapters ([§3.4](../spec/03-architecture.md)), so this
is where every part of the gateway meets — and nothing else. Several points the two sections leave open have
to be settled before a node can run, and a few of them are settled here only because nothing else in the
tree can hold them yet.

What the spec leaves open, or leaves to this crate:

- the exit code of each subcommand beyond "non-zero", and the shape of what `version` prints;
- whether `config check --with-backend` checks the data layout as well as reachability;
- the format of the `SessionId` a node gives a responder's Session, which
  [§19](../spec/19-backend-abstraction.md) leaves to the node;
- how `ostrel contract check|push` names the cluster it reaches and where its bearer token comes from;
- whether `deploy/examples/` ships in this milestone;
- how a node's loops become tasks, which [ADR 0077](0077-core-reapers-sweepers-and-the-node-lease.md) leaves
  to the binary;
- what a node does about the Listeners, ports and sections this release has no code for:
  `ostrel-edge-http` and `ostrel-crypto` are empty crates, so there is no HTTP+SSE edge and no payload
  encryption, and nothing terminates TLS on a Listener.

## Decision

**Two exit codes, and clap's third.** Every subcommand exits `0` when it did what it was asked and `1` when
it refused, with the refusal on stderr and nothing on stdout. A command line the binary does not understand
is clap's own `2`, and `--help` and `--version` are clap's `0`. `serve` exits `0` after it has drained,
which is what [§6.5](../spec/06-deployment-runtime.md) asks for, and `1` when its startup aborts. Distinct
codes per failure were rejected: an operator who must tell a config error from an unreachable Backend reads
the message, and a code nobody can act on differently is a promise to keep for nothing.

**A library with a three-line `main`.** The binary is a thin `main.rs` over a library whose entry point reads
the command line. Every subcommand takes the streams it reads and writes and the source its secrets come
from as parameters, so each of them is run as a user runs it in a test, with buffers for stdout and stderr
and a scripted environment. The composition root is additionally covered by running a node in a test's own
task and by running the real executable as a process.

**Everything before clap lives in one place.** `entry::start` is the only code that reads `argv`, and the
dispatch [§5.1](../spec/05-binary-subcommands.md) asks for is its first statement, before the arguments are
given to clap: a `protoc-gen-ostrel` invocation carries no subcommand at all, only a request on stdin.

**Only the file name of `argv[0]` decides, and the name is spelled once.** `protoc` and `buf` invoke the
plugin through a symlink or a copy, so the path in front of the name is wherever an operator put it and says
nothing; a name the plugin's name is merely part of is not the plugin. `entry::PLUGIN_NAME` is the one place
in the tree that spells it — the generator's crate has no such constant — and both the dispatch and its
tests read it from there.

**In plugin mode no logger is installed at all.** `protoc` reads the response from the plugin's stdout, so
the bytes of the one `CodeGeneratorResponse` must be the only bytes that ever go there, and the only
subscriber this binary has writes to stdout. Rather than give it a second destination for one mode, the
plugin path installs nothing: nothing on the generator's path logs, so there is nothing to lose, and the two
things that can go wrong are already accounted for elsewhere — a contract or parameter the generator refuses
travels in the response's own `error` field with exit status zero, and a request that does not decode or
cannot be read is written to **stderr** and exits non-zero. A failed write of the response is an error of the
process too, reported the same way.

**`config check` and a node's first step are the same code.** `config_check::checked` reads the file, runs
every structural rule, resolves the secret references, builds the cluster Op Policy and compiles every
expression of every section against its own environment, and answers either what a node derives from the
config or **every** problem the config has. No check stops another from running, so one run of `config check`
names everything that is wrong at once; the problems come in the order the checks run, which is the file's
shape, then its references, then its expressions, then the policy they feed.

**`--with-backend` reaches the Backend and does not read its layout.** The `ostrel migrate` Job runs *after*
the ConfigMap is applied, so a `config check` that read the layout would fail in exactly the window the
sequence puts it in. It connects and asks the Backend for its time, which is what "contact the backend"
buys an operator: credentials, address and reachability.

**The in-memory Backend is migrated as it is opened.** Its layout lives in this process, where no Job could
have written it, so `backend::open` migrates it and the layout check of
[§6.4](../spec/06-deployment-runtime.md) step 4 then holds for every Backend alike. `ostrel migrate` on an
in-memory Backend is therefore a no-op that reports the layout, which keeps it idempotent.

**A node refuses to start on anything it cannot serve.** A Listener of kind `http` (no HTTP+SSE edge), a
Listener that configures `tls` (nothing in this release terminates it), and a Listener that requires client
auth where `auth.client` is absent each abort the start, with every unservable Listener named at once. A node
that quietly served nothing on a configured Listener would look healthy and answer nothing. Where
`auth.control` configures no control auth, the control port is **not opened** and a warning says so, because
opening the Admin API unauthenticated is the one thing worse than not opening it.

**`version` prints one JSON line**: the binary's version, the Gateway protocol versions it serves, and the
SDK releases it accepts. The protocol version is the protobuf package the Gateway service is declared in,
read off the generated service name, and the SDK bands are asked of `SupportWindow` minor by minor rather
than restated from how it draws them.

**`keygen` prints the keys document its config key reads**, so that the output of `keygen` is the secret:
`{"keys":[…]}` with one active key in it, and rotation adds the next entry by hand. A payload master key is
32 random bytes, standard base64, named `pk-` followed by eight hex digits of its own SHA-256, so the same
key never appears under two names and a rotated-out key keeps the name the wrapped DEKs reference. `--alg`
names the algorithm of a signing key, and asking for one with `--kind payload` is refused rather than
ignored.

**`secret hash` keeps every character but the line ending** a shell adds, so a secret with spaces or inner
newlines hashes to what the Client presents at the token endpoint.

**`contract check|push` reads `.proto` sources or a descriptor set**, never a mixture, and compiles sources
itself so that a contract is checked without a `protoc`. `--offline` runs every step the config decides and
leaves the breaking-change check to a push that reaches a cluster, which is also the only one that can apply
the ownership rules to a real principal: offline runs as an admin and writes nothing. A cluster is named by
`--control <url>`, required unless `--offline`, and its bearer token is read from `OSTREL_CONTROL_TOKEN`
rather than from a flag, so that it stays out of shell histories and out of the process listing of the
machine the CLI runs on. `--package` names the contract, because the Admin API's body has a package field
and no file tells a node which of its packages is the contract.

**A node's readiness is the set of conditions it has met.** Each of
[§6.3](../spec/06-deployment-runtime.md)'s five is met and withdrawn on its own as the startup sequence
passes and the drain starts, and the one that comes and goes while a node runs — the Backend's — is driven
by a probe that asks the Backend for its time every two seconds, well inside the five-second freshness
window. `/readyz` answers `503` with `{"failing":[…]}`, naming each condition that does not hold.

**A `SessionId` is `s_` and a UUIDv7**, like every other identifier Ostrel generates, which the port leaves
to the node.

**The node's parts are leaked once, and its loops share one task.** Everything a node holds for as long as
it runs — the Backend, the clock, the revisions, the admission, the Sessions — is leaked at startup, which
is what gives the use-case functions the listeners hold the `'static` borrow they need. The reapers and the
sweepers borrow a jitter and a draw the port does not require to be `Sync`, so none of them can be sent to a
task of its own: they interleave on the node's own task, which is what a Backend call every interval needs.
The ports do run in tasks, because a connection must not wait behind a reaper.

**`deploy/examples/` does not ship in this milestone.** The manifests of
[§6.1](../spec/06-deployment-runtime.md) describe objects whose ports serve more than this release does, and
an example that documents a public HTTP Listener nothing serves is worse than none.

## Consequences

- An operator reads a refusal, not a code: every subcommand's stderr names the config key, the Listener or
  the address the refusal is about.
- A node either serves everything its config describes or does not start, so a half-served cluster is not a
  state Ostrel can be in.
- One binary serves two protocols: an operator installs `protoc-gen-ostrel` as a link to `ostrel` and
  `protoc` finds it. A subcommand added to the command line can never shadow the plugin, and the plugin can
  never shadow a subcommand, because the two are told apart before clap sees anything.
- Anything that ever wants to print on the plugin's path has to be told to use stderr, and a logger that
  wrote to stderr would be the only way to give plugin mode one.
- The drain steps that concern SSE streams and streaming calls have nothing to act on while there is no
  HTTP+SSE edge and no streaming; when they arrive, each adds its step where the order already puts it.
- `config check` grows with every section that gains an expression or a secret, in one place.

## Alternatives considered

- **An exit code per kind of failure.** Rejected: nothing an operator or a Job does differs by kind, and a
  code is a promise that outlives the reason for it.
- **Serving a configured `http` Listener as a gRPC one.** Rejected: it would answer a protocol nobody asked
  for on a port an ingress fronts.
- **Opening the control port without control auth.** Rejected: the Admin API writes contracts.
- **Checking the data layout in `config check --with-backend`.** Rejected: the migration Job runs after the
  config is applied, so it would fail in the window the deployment sequence creates.
- **Resolving the secret *values* in `config check`.** Rejected: it checks that the references resolve, which
  is what an operator can fix, and reading a signing key to throw it away buys nothing.
- **Generating a payload master key's name from the date.** Rejected: two keys generated in one day would
  collide, and a name that does not follow the key means a rotated-out key can be renamed under the wrapped
  DEKs that reference it.
- **A `--plugin` flag or an `ostrel codegen` subcommand instead of the `argv[0]` dispatch.** Rejected:
  `protoc` and `buf` decide how they invoke a plugin, and they invoke it by name with no arguments at all.
- **Installing the logger in plugin mode with stdout left alone.** Rejected: it would make a stream nothing
  on that path writes to the one thing standing between a response and an unreadable one.
- **Matching `argv[0]` whole rather than its file name.** Rejected: a plugin is found on `PATH` and invoked
  as `/usr/local/bin/protoc-gen-ostrel`, so a whole-string match would never fire where it matters.
