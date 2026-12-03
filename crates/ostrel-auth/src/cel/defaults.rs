/// The dedup scope expression used when an op sets no `idempotency.scope`, and always for non-idempotent ops: the end
/// user qualified by issuer, else the tenant, else the client; `""` (anonymous) without any of them.
pub const DEFAULT_SCOPE_EXPRESSION: &str = r#"has(user.subject) ? "user:" + user.issuer + "|" + user.subject
  : (tenant != "" ? "tenant:" + tenant
  : (client.id != "" ? "client:" + client.id : ""))"#;
