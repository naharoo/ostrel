use ostrel_config::DekScope as Granularity;

/// What one DEK serves: a tenant and an op, either of which may be all of them (`-` and `*`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DekScope {
    tenant: String,
    op: String,
}

const NO_TENANT: &str = "-";
const NO_OP: &str = "*";

impl DekScope {
    pub fn cluster() -> Self {
        Self {
            tenant: NO_TENANT.to_owned(),
            op: NO_OP.to_owned(),
        }
    }

    /// The scope a call's tenant and op fall in, at the granularity a key provider keeps DEKs.
    pub fn of(granularity: Granularity, tenant: &str, op: &str) -> Self {
        match granularity {
            Granularity::Cluster => Self::cluster(),
            Granularity::Tenant => Self {
                tenant: tenant.to_owned(),
                op: NO_OP.to_owned(),
            },
            Granularity::TenantOp => Self {
                tenant: tenant.to_owned(),
                op: op.to_owned(),
            },
        }
    }

    pub fn tenant(&self) -> &str {
        &self.tenant
    }

    pub fn op(&self) -> &str {
        &self.op
    }
}

#[cfg(test)]
#[path = "scope_test.rs"]
mod scope_test;
