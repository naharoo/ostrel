# 1327. TLS to the RDS is forced by the server, the host verifies through the region truststore, and the nodes encrypt unverified

- Status: Accepted
- Date: 2026-12-25

## Context

Decision 32 of [M12](https://github.com/naharoo/ostrel/blob/b6fb74620/docs/milestones/M12.md) says TLS is forced (`rds.force_ssl`). RDS serves a certificate signed by
Amazon's RDS CA, which no public root program carries: a client that verifies against its system roots refuses it.
ElastiCache never had this problem, because its certificates chain to a publicly trusted Amazon CA. The adapter asks
for TLS by the URL's `sslmode` or the `tls` section, and verifies against the native roots unless a `ca_file` is given
or `insecure_skip_verify` is set; there is no mode that encrypts without verifying by URL alone.

## Decision

1. **The server refuses plaintext**: the parameter group sets `rds.force_ssl = 1`, which is the guarantee the decision
   names, whatever any client asks.
2. **The bench host verifies.** Cloud-init downloads the region's RDS truststore from
   `truststore.pki.rds.amazonaws.com` over verified public TLS and installs it with `update-ca-trust`, so the
   harness's connections (the runner URL carries `sslmode=require`) verify through the native roots, and every psql
   of the bootstrap and the schema drops runs under `PGSSLMODE=verify-full` with `PGSSLROOTCERT` pointing at the
   installed bundle, verifying the server and its name — `require` alone would encrypt to whoever answered and hand
   it the admin password.
3. **The nodes encrypt and do not verify**: their config sets `tls.enabled` with `insecure_skip_verify`, and their URL
   carries no `sslmode`. The node image carries no RDS CA and takes its config from one rendered file; the truststore
   is too large to ride the task definition, and an init container fetching it unverified would prove nothing a
   skipped check does not. Each node logs the adapter's one warning for this at startup, and the runbook expects it.

## Consequences

Everything on the wire is encrypted, and the only unverified hop is node-to-database inside one private subnet whose
security group admits only the nodes and the bench host. A production deployment must not copy this: the operations
guide's TLS guidance (a `ca_file`) stands; this choice is the bench environment's alone.

## Alternatives considered

Committing the truststore and shipping it through the task definition or a secret: the per-region bundle is tens of
kilobytes against the 64 KB definition and secret limits, rotates on Amazon's schedule, and would still be a copy no
check could keep true. Fetching it in the init container: an unverified fetch of a trust anchor authenticates nothing
and adds a network dependency to every task start.
