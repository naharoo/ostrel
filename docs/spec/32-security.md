# 32. Security considerations

| Threat | Mitigation |
|---|---|
| Rogue process registers as responder to steal calls | `authz.serve` (default deny); client auth required on Sessions; group in rule context. |
| Cross-tenant data leak via dedup or attach | Dedup and attach/cancel scoped by computed scope (tenant/principal); keys hashed; conflicts report only call_id. |
| Token replay | Short-lived access tokens (15 min), audience binding, projected k8s tokens with `audience: ostrel`, `jti` checks for private_key_jwt. |
| Stolen client token after client disabled | Registry check on every validation (effective after restart). |
| Algorithm confusion | `none`/HMAC rejected; per-issuer allowed algorithms. |
| SSRF via JWKS URLs | Only URLs from the config file/registry are fetched; no URLs from tokens. |
| CEL denial of service | Expression length limits, cost budgets, evaluation timeouts; expressions only from config and owned contracts. |
| Payload bombs | Size limits at the edge, JSON depth limit, protobuf recursion limit (100 [SD]), max metadata. |
| Sensitive data at rest | Optional AES-256-GCM envelope encryption with KMS; retention minimization; `noeviction` Redis; TLS to Redis recommended (warning otherwise). |
| Sensitive data in telemetry | No payloads/tokens in logs/traces/metrics by default; opt-ins explicit and per op. |
| Control plane exposure | Separate port, internal-only Service, OIDC + roles, audit log, CSRF protection, MCP writes off by default. |
| Secrets in config | Only `*_env`/`*_file` references; `config check` rejects inline secrets. |
| Header injection to responders | Metadata allow-list by prefix; reserved names stripped. |
| Responder spoofing results for other attempts | Results accepted only for attempts assigned to the session's registrations (or resumed by the same client_id) [SD]. |
| Timing of a user token's refusal | A token whose `iss` no configured issuer names is refused before any key lookup, while one whose `iss` is trusted reaches the key cache and may pay a fetch or a signature check, so a caller that holds a valid client token can tell from the latency which `iss` values a node trusts. The detail the caller reads is uniform; only the timing differs. The leak is accepted: it names issuers to a caller that is already authenticated and lets it forge or read nothing [SD]. |
