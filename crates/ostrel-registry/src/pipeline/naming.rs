use ostrel_gateway_proto::identifiers::{
    ContractPackage, ContractPackageError, GroupName, GroupNameError,
};
use ostrel_gateway_proto::ostrel::OpOptions;
use prost_reflect::DescriptorPool;

use crate::contract_descriptor::{ElementPath, read_op_options, read_service_defaults};
use crate::op_policy::SourceLayer;

error_list!(
    /// Every naming error of a contract, the package's first.
    NamingErrors of NamingError
);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NamingError {
    #[error("package {package}: {source}")]
    PackageVersion {
        package: String,
        source: ContractPackageError,
    },
    #[error("{path}: `{text}` is not a group name: {source}")]
    GroupName {
        path: ElementPath,
        text: String,
        source: GroupNameError,
    },
    #[error("{path}: quota name `{name}` is used more than once")]
    DuplicateQuotaName { path: ElementPath, name: String },
}

/// The contract package, when `package` has a major version segment and the options of its services name
/// valid groups and give each quota of a layer its own name. Options that do not decode are left to the
/// options step.
pub(crate) fn check_naming(
    package: &str,
    pool: &DescriptorPool,
) -> Result<ContractPackage, NamingErrors> {
    let mut layer = Vec::new();
    for service in pool
        .services()
        .filter(|service| service.package_name() == package)
    {
        if let Ok(defaults) = read_service_defaults(&service) {
            layer.extend(layer_errors(&defaults, |field| {
                ElementPath::service_option(&service, field)
            }));
        }
        for method in service.methods() {
            if let Ok(options) = read_op_options(&method) {
                layer.extend(layer_errors(&options, |field| {
                    ElementPath::option(&method, field, SourceLayer::Op)
                }));
            }
        }
    }
    match package.parse::<ContractPackage>() {
        Ok(parsed) => NamingErrors::new(layer).map_or(Ok(parsed), Err),
        Err(source) => {
            let mut errors = vec![NamingError::PackageVersion {
                package: package.to_owned(),
                source,
            }];
            errors.extend(layer);
            Err(non_empty(errors))
        }
    }
}

#[expect(
    clippy::expect_used,
    reason = "the caller puts the package error first, so the list is never empty"
)]
fn non_empty(errors: Vec<NamingError>) -> NamingErrors {
    NamingErrors::new(errors).expect("the package error makes the list non-empty")
}

fn layer_errors(options: &OpOptions, path: impl Fn(&str) -> ElementPath) -> Vec<NamingError> {
    let preferred = options
        .group_selection
        .iter()
        .flat_map(|selection| &selection.preferred)
        .filter_map(|text| {
            text.parse::<GroupName>()
                .err()
                .map(|source| NamingError::GroupName {
                    path: path("group_selection.preferred"),
                    text: text.clone(),
                    source,
                })
        });
    let mut seen = Vec::new();
    let duplicates = options.quotas.iter().filter_map(|quota| {
        if seen.contains(&&quota.name) {
            Some(NamingError::DuplicateQuotaName {
                path: path("quotas"),
                name: quota.name.clone(),
            })
        } else {
            seen.push(&quota.name);
            None
        }
    });
    preferred.chain(duplicates).collect()
}

#[cfg(test)]
#[path = "naming_test.rs"]
mod naming_test;
