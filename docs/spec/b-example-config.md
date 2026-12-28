# Appendix B — Example cluster config

```yaml
cluster:
  name: prod-eu

backend:
  kind: redis
  redis:
    url_env: OSTREL_REDIS_URL
    mode: sentinel
    sentinel: { master_name: ostrel, nodes: ["redis-sentinel-0:26379", "redis-sentinel-1:26379", "redis-sentinel-2:26379"] }
    tls: { enabled: true, ca_file: /etc/ostrel/redis-ca.pem }

listeners:
  - name: internal
    kind: grpc
    bind: 0.0.0.0:7700
    expose: [internal]
    require_client_auth: true
    serve_oauth: true
  - name: public
    kind: http
    bind: 0.0.0.0:7710
    expose: [public]
    require_client_auth: false
    accept_user_auth: true
    http: { max_sync_wait: 30s }

control:
  bind: 0.0.0.0:7790
  public_url: https://ostrel-control.internal.acme.com
  session: { cookie_key_env: OSTREL_COOKIE_KEY, ttl: 8h }
  mcp: { enabled: true, allow_writes: false }

responders:
  lease_ttl: 30s
  heartbeat_interval: 10s

defaults:
  op_policy:
    timeout: 30s
    idempotency: { window: 1h }
    retry: { max_attempts: 1 }
    stream: { window_items: 64, idle_timeout: 5m }

caps:
  max_timeout: 4h
  max_capacity_per_session: 256

groups:
  overrides:
    - ops: ["acme.orders.v1.*"]
      group: billing
      group_max_in_flight: 40

tenancy:
  tenant: 'has(user.tenant) ? user.tenant : ("tenant" in client.labels ? client.labels["tenant"] : "")'

auth:
  client:
    issuer: https://ostrel.internal.acme.com
    audience: ostrel-prod
    token_ttl: 15m
    signing_keys_env: OSTREL_SIGNING_KEYS
    federation:
      - name: k8s
        issuer: https://oidc.eks.eu-west-1.amazonaws.com/id/EXAMPLE
        audience: ostrel
        client_id: "claims.sub"
    clients_files: [/etc/ostrel/clients/*.yaml]
  user:
    issuers:
      - name: keycloak
        issuer: https://kc.acme.com/realms/main
        audiences: [ostrel-api]
        attributes:
          subject: "claims.sub"
          tenant: "claims['https://acme.com/tenant']"
          scopes: "claims.scope.split(' ')"
        required_attributes: [subject]
  control:
    issuers:
      - name: corp
        issuer: https://login.acme.com
        audiences: [ostrel-control]
        attributes: { subject: "claims.sub", email: "claims.email", groups: "claims.groups" }
      - name: github
        issuer: https://token.actions.githubusercontent.com
        audiences: [ostrel-control]
        attributes: { subject: "claims.sub", repository: "claims.repository" }
    roles:
      viewer: "has(control.subject)"
      operator: "has(control.groups) && 'ostrel-operators' in control.groups"
      admin: "has(control.groups) && 'ostrel-admins' in control.groups"
    ui: { issuer: corp, client_id: ostrel-ui, client_secret_env: OSTREL_UI_CLIENT_SECRET, scopes: [openid, email, groups], redirect_path: /ui/auth/callback }
    cli: { issuer: corp, client_id: ostrel-cli }
  authz:
    default_call: "false"
    default_serve: "false"

registry:
  ownership:
    - prefix: "acme.orders."
      allow: "has(control.repository) && control.repository == 'acme/orders-service'"

quotas:
  - name: tenant-rate
    ops: ["acme.*"]
    kind: rate
    key: "tenant"
    rate_per_second: 200
    burst: 400

crypto:
  payload_encryption:
    provider: aws-kms
    aws_kms:
      key_id: alias/ostrel-prod
      region: eu-west-1
      dek_scope: tenant_op
    dek_rotation: { max_age: 1h, max_uses: 16777216 }
    dek_cache: { max_entries: 10000, ttl: 5m }

observability:
  otlp: { endpoint: http://otel-collector.observability:4317, protocol: grpc, sample_ratio: 0.1 }
```

The same cluster on the Postgres Backend differs in its `backend` block alone; a second, smaller example shows that block in a minimal cluster whose command connections go through a transaction pooler while the `LISTEN` connections take a direct URL ([§21a](21a-backend-postgres.md)):

```yaml
cluster:
  name: prod-eu

backend:
  kind: postgres
  postgres:
    url_env: OSTREL_POSTGRES_URL            # through the pooler
    schema: ostrel
    pool_size: 16
    command_timeout: 2s
    tls: { enabled: true, ca_file: /etc/ostrel/postgres-ca.pem }
    notifications:
      enabled: true
      url_env: OSTREL_POSTGRES_LISTEN_URL   # straight to the server: LISTEN needs a session
      connections: 2

listeners:
  - name: internal
    kind: grpc
    bind: 0.0.0.0:7700
    expose: [internal]
    require_client_auth: true
    serve_oauth: true

auth:
  client:
    issuer: https://ostrel.internal.acme.com
    audience: ostrel-prod
    signing_keys_env: OSTREL_SIGNING_KEYS
  authz: { default_call: "false", default_serve: "false" }
```

A third example shows the Redis Backend made of several shards: `backend.redis.shards` lists one endpoint per shard in shard order, each by the environment variable that holds its URL, and takes the place of `url`/`url_env` ([§21](21-backend-redis.md)):

```yaml
cluster:
  name: prod-eu

backend:
  kind: redis
  redis:
    shards:
      - url_env: OSTREL_REDIS_URL
      - url_env: OSTREL_REDIS_URL_1

listeners:
  - name: internal
    kind: grpc
    bind: 0.0.0.0:7700
    expose: [internal]
    require_client_auth: true
    serve_oauth: true

auth:
  client:
    issuer: https://ostrel.internal.acme.com
    audience: ostrel-prod
    signing_keys_env: OSTREL_SIGNING_KEYS
  authz: { default_call: "false", default_serve: "false" }
```
