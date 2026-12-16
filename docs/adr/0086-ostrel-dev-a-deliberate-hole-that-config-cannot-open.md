# 0086. `ostrel dev`: a deliberate hole that no config can open

- Status: Accepted. Amended by [0092](0092-contract-answers-config-check-no-secrets-and-the-reach-of-the-dev-scan.md); [0262](0262-ostrel-dev-reads-the-claims-of-a-user-token-without-verifying-them-and-serve-never-does.md): a dev node reads the claims of a user token unverified, which this ADR left unbuilt, and [0263](0263-user-tokens-are-verified-at-admission-by-the-issuers-of-auth-user-and-a-public-listener-requires-one.md): the data plane no longer rejects every user token, [0431](0431-the-control-flags-of-adrs-0086-and-0089-are-the-ones-adr-0414-replaced.md)
- Date: 2026-12-05

## Context

[§5.2](../spec/05-binary-subcommands.md) describes `ostrel dev` as a node with permissive auth: any client
may obtain a token with any `client_id` and no credentials, SDKs may connect with no token, user tokens are
trusted without a signature check, rules that an op does not define allow every call, the control plane has no
login, and the in-memory Backend is used whatever the config says. It is a deliberate security hole, so its
safety is part of the feature: the risk is not that `dev` is permissive but that something other than the
subcommand makes a node permissive, or that a dev node is mistaken for a protected one.

[§5.2](../spec/05-binary-subcommands.md) and [§6.2](../spec/06-deployment-runtime.md) leave several points to
this decision: the listeners and ports of a dev node, what its control port accepts, what it does about a
config file and about addresses that are not loopback, the banner, and the identity of a caller with no token.

Two facts about the tree shaped the decision:

- The rules `dev` loosens live in `ostrel-auth` and `ostrel-core`, and the composition root holds no business
  rule ([ADR 0023](0023-clean-architecture-crate-dependency-rule.md)), so each loosening is a seam in the crate
  that owns the rule, not a policy in `ostrel`.
- The data plane accepts **no user token** in this release: `identify_caller` answers `UserTokenUnsupported`
  to one, and the on-behalf-of path arrives with User auth. There is nothing for a dev node to loosen there.

## Decision

**Dev mode is selected by the `dev` subcommand and by nothing else.** There is no config key, environment
variable or flag of `serve` that reaches it: `serve` parses its config with `deny_unknown_fields`, so a `dev`
key is refused as any unknown key is, and the permissive constructors (`ClientAuth::open_to_anyone`,
`ControlAuth::open_to_anyone`, `AuthzDefaults::allow_all`) are named only under `crates/ostrel/src/dev`, which
a test scans for. A node built by `serve` has a client auth that admits no `client_id` nobody registered and
no caller without a token, and tests assert both over a real `serve` node.

**A dev node is the node `serve` starts, from different inputs.** `node::run` is the startup sequence; a
`Start` value says where its config, client auth and control auth come from and whether it announces itself,
and that is the whole difference. There is no second node.

**The in-memory Backend is used whatever the config says, and the config's own is never touched.** The dev
config replaces the `backend` section before anything reads it and is checked without resolving a secret
reference, so a `backend.redis.url_env` is neither read nor connected to. A test hands the node a recording
secret source and asserts nothing was asked for.

**A config file is allowed, and its `backend` and `auth` sections are ignored, loudly.** `--config` left at its
default with nothing mounted there gives the built-in config; a path the user gave is read and refused when it
cannot be, never replaced by the built-in one. The `backend`, `auth.client`, `auth.user`, `auth.control` and
`auth.authz` sections are replaced, and the banner names every one the file set, so nobody believes they
protect a dev node. Every other section (listeners, caps, defaults, tenancy, housekeeping) is kept, which is
what lets a developer try a contract against the limits of the deployment.

**A dev node binds loopback only, and refuses anything else [SD].** Every Listener, the control port and the
ops port must be `localhost`, an IPv4 address in `127.0.0.0/8` or `[::1]`; any other host, including the
unspecified addresses and a host name that is not `localhost`, is refused with the config key that set it,
before the banner and before any port is bound. A host name other than `localhost` is not resolved, so it is
not loopback. The ports of a config file whose binds are `0.0.0.0` therefore have to be changed to try it in
dev; the alternative, rebinding them, would make a node answer on an address its config did not name.

**The built-in config serves one gRPC Listener and two ports [SD].** A gRPC Listener `dev` on `127.0.0.1:7700`
that requires client auth, the control port on `127.0.0.1:7790` and the ops port on `127.0.0.1:9090`, which are
the defaults of [§6.2](../spec/06-deployment-runtime.md). The public HTTP Listener on 7710 is left out because
no HTTP+SSE edge exists in this release and a node refuses to start on a Listener it cannot serve. There is no
UI to enable without a login.

**Client auth admits everyone and signs with a key of its own [SD].** Any `client_id` obtains a token with no
credential (a secret it sends is ignored, and an empty or missing `client_id` is refused as invalid); the
grant-type and scope rules and the token endpoint's rate limits still hold. A caller that presents no token is
the client `dev`, for an RPC and for a responder Session alike, with no labels and an expiry a century away,
since no token will renew it. A token that is presented is still verified. The node signs with an Ed25519 key
generated at start and never stored, so a token of an earlier start is refused, and nothing a developer
obtains in dev is valid anywhere else.

**Authorization defaults to allow.** `auth.authz` is replaced by `true` for `default_call`, `default_serve`
and `default_cancel`: the spec's "the default rule when none is defined is `true`" is read as all three
defaults, because a dev node that allowed calls but not responders would not serve a call. A rule an op or
contract does define is evaluated as everywhere else.

**The control port accepts any bearer token, as an admin named `dev` [SD].** The Admin API reads a bearer
token before it asks the control auth anything, so a request with none is refused (`401`) while any token
at all is accepted, and `ostrel contract push --control` needs only `OSTREL_CONTROL_TOKEN` set to something.
Accepting a request with no `Authorization` header would change `ostrel-control`, which this change leaves
alone; nothing a developer does needs it.

**The banner is written to the error stream before the first port is bound, on every start.** It names what is
open, the addresses the node listens on, the config it runs on and what it ignored from it
(`crates/ostrel/src/dev/banner.rs` holds the text, and a test pins it). It is written as one block, not
logged, so that `--log-level error` cannot hide it. A banner that cannot be written aborts the start: a hole
whose warning could not be shown does not open. A test probes the node's ports from inside the banner stream
and asserts that none accepts yet, which pins the order, and another starts a node twice.

**A dev node emits the single-replica warning like any node on the in-memory Backend.** The warning belongs to
the Backend kind, not to the subcommand, and a dev node is on that Backend; suppressing it would take a second
rule in the node's loops for the sake of a log line a developer reads once. The banner already says the
Backend is local to the process.

**Unverified user tokens are not built, and the banner makes no claim about them.** The spec asks for
on-behalf-of tokens "parsed without signature verification and their claims used as-is, attribute mappings
still applying". The data plane rejects every user token in this release, so a dev node that parsed one would
have nowhere to use it, and the code to do so (`ostrel-auth`'s issuer mapping without its keys, and an
asynchronous `identify_caller` in `ostrel-core`) is the User auth work of the milestone that adds user tokens.
That work must give dev mode its unverified path and add its line to the banner.

## Consequences

- The only way to a permissive node is `ostrel dev`, and a dev node can be recognised by its banner on every
  start. Putting `ostrel dev` behind a public address is refused by the node itself.
- The seams outside `ostrel` are small and each is covered where it lives: `HostPort::is_loopback` and
  `AuthzDefaults::allow_all` (`ostrel-config`), `ClientAuth::open_to_anyone`, `tokenless_client`,
  `TokenRequest::open_client_id`, `AccessTokens::validate_unregistered` and `ControlAuth::open_to_anyone`
  (`ostrel-auth`), and the line of `identify_caller` that asks the client auth who a caller without a token is
  (`ostrel-core`). A future change that wants another permissive behaviour adds its seam to the crate that
  owns the rule.
- Anything the node reads from `ClusterConfig` that is not a section replaced here still comes from the file,
  so a new section that names a secret or a remote system must be added to what dev replaces, or it will be
  read.
- Running a production config through `dev` needs its binds changed. That is the price of never rebinding.

## Alternatives considered

- **A config key or a flag of `serve` for permissive auth.** Rejected: it is how this ends up in production.
- **Rebinding the binds of a file to loopback.** Rejected: a node that listens on an address its config did
  not name is harder to reason about than one that refuses to start.
- **Resolving the ignored sections and failing on them.** Rejected: reading a production secret to throw it
  away is the exposure this decision exists to avoid.
- **Accepting a control request with no `Authorization` header.** Rejected for now: it needs a change to the
  control port's request handling for a convenience nobody needs while the CLI always sends a token.
- **A dev-only banner logged at WARN.** Rejected: a log level can hide it.
