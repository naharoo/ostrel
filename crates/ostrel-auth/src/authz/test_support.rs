//! Identities and a compiler shared by the authorization unit tests.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use ostrel_gateway_proto::identifiers::{CallId, GroupName, OpId};

use crate::cel::{CallIdentity, CallerIdentity, CelCompiler, CelLimits, ClientIdentity};

pub(crate) const NOW: SystemTime = SystemTime::UNIX_EPOCH;

pub(crate) fn compiler() -> CelCompiler {
    compiler_with(100_000, Duration::from_hours(1))
}

pub(crate) fn compiler_with(max_cost: u64, eval_timeout: Duration) -> CelCompiler {
    CelCompiler::new(CelLimits::new(4096, max_cost, eval_timeout).unwrap())
}

/// A compiler whose evaluations have no time left when they start.
pub(crate) fn compiler_with_time_spent(max_cost: u64) -> CelCompiler {
    CelCompiler::new(CelLimits::already_spent(4096, max_cost))
}

pub(crate) fn client(id: &str, labels: &[(&str, &str)]) -> ClientIdentity {
    ClientIdentity {
        id: id.to_owned(),
        labels: labels
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect::<BTreeMap<_, _>>(),
    }
}

pub(crate) fn op() -> OpId {
    "acme.orders.v1.Orders/PlaceOrder".parse().unwrap()
}

pub(crate) fn group(name: &str) -> GroupName {
    name.parse().unwrap()
}

/// A call created by client `client_id` in dedup scope `scope`.
pub(crate) fn call(client_id: &str, scope: &str) -> CallIdentity {
    CallIdentity {
        id: CallId::generate(),
        op: op(),
        tenant: String::new(),
        scope: scope.to_owned(),
        client_id: client_id.to_owned(),
        user_issuer: String::new(),
        user_subject: String::new(),
    }
}

/// A party with client id `client_id` whose dedup scope for the call's op is `scope`.
pub(crate) fn caller(client_id: &str, scope: &str) -> CallerIdentity {
    CallerIdentity {
        client: client(client_id, &[]),
        scope: scope.to_owned(),
        ..CallerIdentity::default()
    }
}
