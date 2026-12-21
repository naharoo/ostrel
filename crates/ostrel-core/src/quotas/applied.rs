//! The quotas a call is held to, with the key each is held under.

use ostrel_auth::cel::{CelEnvironment, RequestSchema, Variables};
use ostrel_backend::types::{QuotaCheck, quota_key_hash};
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_registry::op_policy::{PolicyField, SourceLayer};
use prost_reflect::ReflectMessage as _;

use crate::admission::op_expressions::{CallContext, compile};
use crate::admission::rejection::Rejection;
use crate::quotas::definition::{Enforcement, QuotaDefinition, QuotaSource, QuotaTerms};

/// The key of the quota of a caller nobody identified, which every such caller shares. It is for reading in a
/// log or a debug output only: what keeps it from the counter of an identified caller whose key computes to
/// the same text is [`AppliedQuota::anonymous`].
pub const ANONYMOUS_KEY: &str = "<anonymous>";

/// A quota of the call with the key its expression computed for the call.
#[derive(Debug, Clone, PartialEq)]
pub struct AppliedQuota {
    pub name: String,
    /// The op whose own quota this is; none for a cluster quota, which its ops share.
    pub owner: Option<OpId>,
    pub key: String,
    /// Whether the call is of a caller nobody identified, whose `key` is [`ANONYMOUS_KEY`]. Such a quota is
    /// held under a counter that no computed key can name.
    pub anonymous: bool,
    pub terms: QuotaTerms,
    pub enforcement: Enforcement,
}

impl AppliedQuota {
    /// What the Backend and the local ledger hold the quota's state under. The name handed to the hash is a
    /// domain tag (`o` for an op's own quota, `c` for a cluster quota) and the length-prefixed parts, so no name or
    /// key, whatever bytes it holds, makes one quota's name another's, and ops that name their quotas alike never
    /// share a counter. An anonymous quota is hashed under an `a` before that tag, so no computed key reaches its
    /// counter.
    pub fn key_hash(&self) -> [u8; 32] {
        let name = &self.name;
        let hashed_name = match &self.owner {
            Some(op) => {
                let op = op.to_string();
                format!("o{}:{op}{}:{name}", op.len(), name.len())
            }
            None => format!("c{}:{name}", name.len()),
        };
        if self.anonymous {
            return quota_key_hash(&format!("a{hashed_name}"), &self.key);
        }
        quota_key_hash(&hashed_name, &self.key)
    }
}

/// Computes the key of each quota for the call. A quota whose key is empty does not apply to the call, which
/// is how a quota keyed by who calls leaves out a caller that only a user or only a client identified and whose
/// key reads what it lacks. A caller that nobody identified is held to such a quota under the key all such
/// callers share. Whether the caller is anonymous is a fact of the [`Caller`](crate::admission::caller::Caller), never read from the key.
pub fn resolve_quotas(
    definitions: &[QuotaDefinition],
    context: &CallContext<'_>,
    compiler: &ostrel_auth::cel::CelCompiler,
) -> Result<Vec<AppliedQuota>, Rejection> {
    let mut applied = Vec::with_capacity(definitions.len());
    for definition in definitions {
        let (layer, schema) = match definition.source {
            QuotaSource::Op => (
                SourceLayer::Op,
                RequestSchema::Message(context.request.descriptor()),
            ),
            QuotaSource::Cluster => (SourceLayer::Cluster, RequestSchema::Unavailable),
        };
        let expression = compile(
            compiler,
            &definition.key,
            layer,
            CelEnvironment::QuotaKey(schema),
        )
        .map_err(|error| Rejection::ExpressionUncompilable {
            field: PolicyField::Quotas,
            error,
        })?;
        let key = expression
            .evaluate(&Variables::Call {
                client: &context.caller.client,
                user: &context.caller.user,
                tenant: &context.caller.tenant,
                request: context.request,
                op: context.op,
                now: context.now,
            })
            .map_err(Rejection::QuotaKeyUnresolved)?;
        let anonymous = key.is_empty() && context.caller.anonymous;
        let key = if anonymous {
            ANONYMOUS_KEY.to_owned()
        } else {
            key
        };
        if !key.is_empty() {
            applied.push(AppliedQuota {
                name: definition.name.clone(),
                owner: match definition.source {
                    QuotaSource::Op => Some(context.op.clone()),
                    QuotaSource::Cluster => None,
                },
                key,
                anonymous,
                terms: definition.terms,
                enforcement: definition.enforcement,
            });
        }
    }
    Ok(applied)
}

/// The quotas the Backend enforces inside `admit`, as it takes them.
pub fn exact_checks(applied: &[AppliedQuota]) -> Vec<QuotaCheck> {
    applied
        .iter()
        .filter(|quota| quota.enforcement == Enforcement::Exact)
        .map(|quota| {
            let key_hash = quota.key_hash();
            match quota.terms {
                QuotaTerms::Rate {
                    rate_per_second,
                    burst,
                } => QuotaCheck::Rate {
                    name: quota.name.clone(),
                    key_hash,
                    rate_per_second,
                    burst,
                },
                QuotaTerms::Concurrency { max_in_flight } => QuotaCheck::Concurrency {
                    name: quota.name.clone(),
                    key_hash,
                    max_in_flight,
                },
            }
        })
        .collect()
}

/// The quotas this node enforces for its share.
pub fn local_quotas(applied: &[AppliedQuota]) -> impl Iterator<Item = &AppliedQuota> {
    applied
        .iter()
        .filter(|quota| quota.enforcement == Enforcement::Local)
}

#[cfg(test)]
#[path = "applied_test.rs"]
mod applied_test;
