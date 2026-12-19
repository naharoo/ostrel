# 5. Binary & subcommands

The single binary `ostrel` exposes these subcommands (clap). Global flags: `--config <path>` (default `/etc/ostrel/ostrel.yaml`), `--log-format json|text` (default json), `--log-level`.

| Subcommand | Purpose |
|---|---|
| `ostrel serve` | Run a node (data listeners, control port, ops port, reapers). |
| `ostrel migrate` | Initialize/upgrade the backend's layout; idempotent; run as a k8s Job before rollout. Exits 0 on success. |
| `ostrel dev` | Single-process development mode: in-memory backend, permissive auth ([§5.2](05-binary-subcommands.md)), all listeners on localhost defaults, UI enabled without login. |
| `ostrel config check` | Load and fully validate the config file (incl. CEL compilation, key material presence via env, issuer URLs syntactically valid). Exits non-zero with a list of errors. Does not contact the backend unless `--with-backend`; does not resolve secret references with `--no-secrets`. |
| `ostrel ctl <…>` | Control-plane CLI ([§29.4](29-control-plane.md)). |
| `ostrel contract check <files…>` | Dry-run contract validation against a cluster (calls Admin API `:check`), or `--offline` for local-only checks (no breaking-change check). |
| `ostrel contract push <files…>` | Push a contract (calls Admin API). Flags: `--force` (admin only, breaking rollback). |
| `ostrel keygen` | Generate a signing key (JWK, Ed25519 default) or a static payload encryption key; prints JSON to stdout. Flags: `--kind signing|payload`, `--alg EdDSA|ES256`. |
| `ostrel secret hash` | Read a client secret from stdin, print its argon2id PHC string. |
| `ostrel version` | Print binary version, gateway protocol versions, supported SDK window. |

## 5.1 Busybox-style codegen

If `argv[0]`'s file name is `protoc-gen-ostrel` (e.g. via symlink), the binary MUST act as a protoc/buf plugin: read a `CodeGeneratorRequest` from stdin, write a `CodeGeneratorResponse` to stdout ([§30.8](30-sdks-codegen.md)). No other output on stdout.

## 5.2 `ostrel dev` permissive auth

In dev mode:
- Client auth: any client may obtain a token with `client_id` = any string and no credentials at the token endpoint; SDKs MAY also connect with no token (identity `dev`).
- User auth: on-behalf-of tokens are parsed without signature verification and their claims used as-is (attribute mappings still apply if configured); a token that no configured issuer matches takes the fixed default mapping (`subject` from `sub`, the issuer `ostrel:unverified-claims`) [SD] ([ADR 0262](../adr/0262-ostrel-dev-reads-the-claims-of-a-user-token-without-verifying-them-and-serve-never-does.md), [ADR 0286](../adr/0286-a-dev-node-applies-the-attribute-mappings-of-the-configured-issuer-a-token-names-and-gives-any-other-token-the-fixed-mapping.md)); a startup banner warns loudly.
- Authz rules evaluate normally, but the default rule when none is defined is `true` (allow).
- Control plane: no login, all roles. A dev node refuses every bind that is not loopback; `ostrel dev --control-bind HOST:PORT` replaces the control port's bind and `ostrel dev --data-bind HOST:PORT` replaces the bind of its gRPC Listener, and they are the only ways to put either elsewhere [SD] ([ADR 0744](../adr/0744-ostrel-dev-takes-a-control-bind-and-says-so-loudly-where-it-is-not-loopback.md), [ADR 0901](../adr/0901-ostrel-dev-takes-a-data-bind-and-says-so-loudly-where-it-is-not-loopback.md)): a bind that is not loopback is named in the startup banner as an exposure, and the other binds stay loopback. The test kits of the other languages publish both.
- The in-memory backend is used regardless of config.

## 5.3 `serve` with the in-memory backend

`serve` MAY run with `backend.kind: memory`. It MUST log a WARN at startup and every 10 minutes [SD] stating that only a single replica is supported. It MUST also record its `node_id` in the in-memory node table; there is no way to detect other replicas, so correctness with >1 replica is undefined.
