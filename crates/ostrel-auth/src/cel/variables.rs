use std::time::SystemTime;

use ostrel_gateway_proto::identifiers::{GroupName, OpId};
use prost_reflect::DynamicMessage;

use super::environment::VariableSet;
use super::identity::{Attributes, CallIdentity, CallerIdentity, Claims, ClientIdentity};

/// The values an expression is evaluated with, one variant per [`VariableSet`].
#[derive(Debug, Clone, Copy)]
pub enum Variables<'a> {
    Claims {
        claims: &'a Claims,
    },
    Tenancy {
        client: &'a ClientIdentity,
        user: &'a Attributes,
    },
    Call {
        client: &'a ClientIdentity,
        user: &'a Attributes,
        tenant: &'a str,
        request: &'a DynamicMessage,
        op: &'a OpId,
        now: SystemTime,
    },
    Scope {
        client: &'a ClientIdentity,
        user: &'a Attributes,
        tenant: &'a str,
        op: &'a OpId,
    },
    Serve {
        client: &'a ClientIdentity,
        op: &'a OpId,
        group: &'a GroupName,
        now: SystemTime,
    },
    Cancel {
        call: &'a CallIdentity,
        caller: &'a CallerIdentity,
        op: &'a OpId,
        now: SystemTime,
    },
    Control {
        control: &'a Attributes,
        now: SystemTime,
    },
}

impl Variables<'_> {
    pub fn set(&self) -> VariableSet {
        match self {
            Self::Claims { .. } => VariableSet::Claims,
            Self::Tenancy { .. } => VariableSet::Tenancy,
            Self::Call { .. } => VariableSet::Call,
            Self::Scope { .. } => VariableSet::Scope,
            Self::Serve { .. } => VariableSet::Serve,
            Self::Cancel { .. } => VariableSet::Cancel,
            Self::Control { .. } => VariableSet::Control,
        }
    }
}

#[cfg(test)]
#[path = "variables_test.rs"]
mod variables_test;
