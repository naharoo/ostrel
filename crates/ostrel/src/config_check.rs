//! Everything a node checks about its cluster config, and everything it derives from one that holds.
//!
//! `ostrel config check` and the first step of a node's startup run exactly this: the structural rules, the
//! cluster Op Policy, every expression against its own environment, and the secret references. Every check
//! runs, so one run names every problem the config has.

use std::fmt;
use std::path::Path;

use ostrel_auth::authz::{AuthzDefaultRules, AuthzDefaultsError};
use ostrel_auth::cel::{
    Attributes, CelCompiler, CelEnvironment, CelLimits, CelLimitsError, ClientIdentity,
    CompileError, RequestSchema,
};
use ostrel_auth::client::{
    Federation, FederationSetupError, HttpJwksFetcher, JwksFetcherBuildError, JwksRefreshPolicy,
    JwksRefreshPolicyError, JwksSource,
};
use ostrel_auth::control::{ControlAuth, ControlRoleError};
use ostrel_auth::tenancy::{TenancyError, TenantExpression};
use ostrel_auth::token_issuers::{TokenIssuers, TokenIssuersSetupError};
use ostrel_config::{
    BackendKind, ClusterConfig, ConfigDuration, JwksConfig, KeyProviderKind, LoadError,
    SecretSource, TokenIssuer, UserTokens, Violation, inert_sections_set,
};
use ostrel_core::quotas::definition::{QuotaDefinitionError, cluster_definition};
use ostrel_registry::ContractRules;
use ostrel_registry::op_policy::{ClusterPolicy, ClusterPolicyProblem};
use ostrel_registry::pipeline::{Ownership, OwnershipRuleError};

use crate::backend;
use crate::secrets::{SecretProblem, unreadable_secrets};

/// Whether a check reads the config's `*_env` and `*_file` references; `--no-secrets` does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Secrets {
    Resolve,
    Skip,
}

/// Whether a check contacts the Backend; only `--with-backend` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendReach {
    Contact,
    Skip,
}

/// An expression of the config that does not compile, at the config key that set it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{key}: {source}")]
pub struct ExpressionProblem {
    pub key: String,
    #[source]
    pub source: CompileError,
}

/// One way a cluster config is wrong. Every variant names the config key it concerns.
#[derive(Debug, thiserror::Error)]
pub enum ConfigProblem {
    #[error(transparent)]
    Unreadable(#[from] LoadError),
    #[error("{0}")]
    Structural(Violation),
    #[error("{0}")]
    Policy(ClusterPolicyProblem),
    #[error(transparent)]
    CelLimits(#[from] CelLimitsError),
    #[error(transparent)]
    AuthzDefaults(#[from] AuthzDefaultsError),
    #[error(transparent)]
    Tenancy(#[from] TenancyError),
    #[error(transparent)]
    ControlRoles(#[from] ControlRoleError),
    #[error(transparent)]
    Ownership(#[from] OwnershipRuleError),
    #[error(transparent)]
    TokenIssuers(#[from] TokenIssuersSetupError),
    #[error(transparent)]
    Federation(#[from] FederationSetupError),
    #[error(transparent)]
    KeySetFetcher(#[from] JwksFetcherBuildError),
    #[error(transparent)]
    KeySetRefresh(#[from] JwksRefreshPolicyError),
    #[error(transparent)]
    Expression(#[from] ExpressionProblem),
    #[error("{key}: {source}")]
    Quota {
        key: String,
        #[source]
        source: QuotaDefinitionError,
    },
    #[error(transparent)]
    Secret(#[from] SecretProblem),
    #[error(transparent)]
    Backend(#[from] backend::BackendOpenError),
}

impl PartialEq for ConfigProblem {
    /// Problems are compared by what they say, which is what a reader of a `config check` run sees.
    fn eq(&self, other: &Self) -> bool {
        self.to_string() == other.to_string()
    }
}

/// Every problem one cluster config has, in the order the checks found them. Never empty.
#[derive(Debug)]
pub struct ConfigProblems(Vec<ConfigProblem>);

impl ConfigProblems {
    pub fn problems(&self) -> &[ConfigProblem] {
        &self.0
    }
}

impl fmt::Display for ConfigProblems {
    /// One problem per line, so that a run's output is read and grepped line by line.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut problems = self.0.iter();
        if let Some(first) = problems.next() {
            write!(f, "{first}")?;
        }
        problems.try_for_each(|problem| write!(f, "\n{problem}"))
    }
}

impl std::error::Error for ConfigProblems {}

/// What `config check` accepts and a person should still read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigWarning {
    /// A cluster quota keyed by who calls, beside a Listener that takes callers nobody identified: what happens to
    /// such a caller is the `clause`.
    QuotaKeyAnonymous {
        index: usize,
        quota: String,
        clause: &'static str,
        listener: String,
    },
    /// A section the file sets that this release accepts and does nothing with.
    InertSection { section: &'static str },
    /// MCP is served and the file names no public URL, so the endpoint's resource metadata names the address the
    /// control port bound.
    McpResourceUnnamed,
    /// A heartbeat interval a Backend command that times out can outlast.
    HeartbeatNotAboveCommandTimeout {
        backend: BackendKind,
        interval: ConfigDuration,
        command_timeout: ConfigDuration,
    },
}

impl fmt::Display for ConfigWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::QuotaKeyAnonymous {
                index,
                quota,
                clause,
                listener,
            } => write!(
                f,
                "quotas[{index}].key: QUOTA_KEY_ANONYMOUS: quota `{quota}` {clause}; listener `{listener}` has `require_client_auth: false`"
            ),
            Self::InertSection { section } => write!(
                f,
                "{section}: SECTION_INERT: this release accepts the section and does nothing with it"
            ),
            Self::McpResourceUnnamed => f.write_str(
                "control.public_url: MCP_RESOURCE_UNNAMED: `control.mcp.enabled` is true and `control.public_url` is not set, so the protected resource metadata of the MCP endpoint names the address the control port bound, which is not the one clients reach it at behind a proxy or a load balancer",
            ),
            Self::HeartbeatNotAboveCommandTimeout {
                backend,
                interval,
                command_timeout,
            } => write!(
                f,
                "responders.heartbeat_interval: HEARTBEAT_NOT_ABOVE_COMMAND_TIMEOUT: the interval {interval} is not greater than `backend.{backend}.command_timeout` {command_timeout}, so a Backend command that times out outlasts the interval and the heartbeat step of a Session is given up at its deadline"
            ),
        }
    }
}

/// Everything a node derives from a config that holds: the config itself, the compiler every expression of
/// the cluster was checked with, the cluster Op Policy, and the auth the cluster configured.
///
/// What needs a secret's value rather than its presence — the signing keys, the client registry — is not
/// here: `config check` resolves the references without reading what they hold.
pub struct CheckedConfig {
    pub config: ClusterConfig,
    pub cel: CelCompiler,
    pub policy: ClusterPolicy,
    pub authz_defaults: AuthzDefaultRules,
    pub tenant: TenantExpression,
    pub federation: Federation,
    /// The issuers of on-behalf-of user tokens; none when `auth.user` is unset.
    pub user_tokens: Option<TokenIssuers>,
    /// The control-plane auth; none when `auth.control` is unset.
    pub control: Option<ControlAuth>,
    pub ownership: Ownership,
    pub warnings: Vec<ConfigWarning>,
}

impl CheckedConfig {
    /// Checks everything about the config and derives what a node needs from it, or reports every problem.
    pub fn of(
        config: ClusterConfig,
        secrets: Secrets,
        source: &SecretSource<'_>,
    ) -> Result<Self, ConfigProblems> {
        Self::of_reading(config, UserTokens::VerifiedByIssuers, secrets, source)
    }

    /// [`Self::of`] for a node that reads user tokens as `reading` says: a dev node reads them unverified,
    /// so its listeners need no issuer to verify them with.
    pub fn of_reading(
        config: ClusterConfig,
        reading: UserTokens,
        secrets: Secrets,
        source: &SecretSource<'_>,
    ) -> Result<Self, ConfigProblems> {
        let mut problems = Vec::new();
        problems.extend(structural_problems(&config, reading));
        if secrets == Secrets::Resolve {
            problems.extend(
                unreadable_secrets(&config, source)
                    .into_iter()
                    .map(ConfigProblem::Secret),
            );
        }
        let limits = CelLimits::try_from(&config.auth.cel);
        let cel = match limits {
            Ok(limits) => CelCompiler::new(limits),
            Err(unusable) => {
                problems.push(unusable.into());
                return Err(ConfigProblems(problems));
            }
        };
        let authz_defaults = pushed(
            AuthzDefaultRules::compile(&cel, &config.auth.authz),
            &mut problems,
        );
        let tenant = pushed(
            TenantExpression::compile(&cel, &config.tenancy),
            &mut problems,
        );
        let control = pushed(control_auth(&config, &cel), &mut problems);
        let ownership = pushed(
            Ownership::compile(&config.registry.ownership, &cel).map_err(ConfigProblem::from),
            &mut problems,
        );
        let user_tokens = pushed(user_tokens(&config, &cel), &mut problems);
        let federation = pushed(federation(&config, &cel), &mut problems);
        let policy = match ClusterPolicy::from_config(&config) {
            Ok(policy) => Some(policy),
            Err(error) => {
                problems.extend(error.problems().iter().cloned().map(ConfigProblem::Policy));
                None
            }
        };
        problems.extend(cluster_expression_problems(&config, &cel));
        problems.extend(cluster_quota_problems(&config));
        let mut warnings = cluster_quota_warnings(&config, &cel, anonymous_tenant(tenant.as_ref()));
        warnings.extend(heartbeat_warning(&config));
        warnings.extend(mcp_warning(&config));
        warnings.extend(
            inert_sections_set(&config)
                .into_iter()
                .map(|section| ConfigWarning::InertSection { section }),
        );
        if problems.is_empty()
            && let (
                Some(authz_defaults),
                Some(tenant),
                Some(control),
                Some(ownership),
                Some(user_tokens),
                Some(federation),
                Some(policy),
            ) = (
                authz_defaults,
                tenant,
                control,
                ownership,
                user_tokens,
                federation,
                policy,
            )
        {
            return Ok(Self {
                config,
                cel,
                policy,
                authz_defaults,
                tenant,
                federation,
                user_tokens,
                control,
                ownership,
                warnings,
            });
        }
        Err(ConfigProblems(problems))
    }
}

/// Keeps what was derived, or remembers why it could not be.
fn pushed<T, E: Into<ConfigProblem>>(
    derived: Result<T, E>,
    problems: &mut Vec<ConfigProblem>,
) -> Option<T> {
    match derived {
        Ok(derived) => Some(derived),
        Err(problem) => {
            problems.push(problem.into());
            None
        }
    }
}

fn cluster_quota_problems(config: &ClusterConfig) -> Vec<ConfigProblem> {
    config
        .quotas
        .iter()
        .enumerate()
        .filter_map(|(index, quota)| {
            cluster_definition(quota)
                .err()
                .map(|source| ConfigProblem::Quota {
                    key: format!("quotas[{index}]"),
                    source,
                })
        })
        .collect()
}

/// A warning where the control port is served, MCP is on and no public URL says where clients reach it.
fn mcp_warning(config: &ClusterConfig) -> Option<ConfigWarning> {
    (config.auth.control.is_some()
        && config.control.mcp.enabled
        && config.control.public_url.is_none())
    .then_some(ConfigWarning::McpResourceUnnamed)
}

/// A warning where the heartbeat interval is not greater than the command timeout of the Backend the cluster
/// runs on; the in-memory Backend has none.
fn heartbeat_warning(config: &ClusterConfig) -> Option<ConfigWarning> {
    let backend = config.backend.kind;
    let command_timeout = match backend {
        BackendKind::Memory => return None,
        BackendKind::Redis => config.backend.redis.as_ref()?.command_timeout,
        BackendKind::Postgres => config.backend.postgres.as_ref()?.command_timeout,
    };
    let interval = config.responders.heartbeat_interval;
    (interval <= command_timeout).then_some(ConfigWarning::HeartbeatNotAboveCommandTimeout {
        backend,
        interval,
        command_timeout,
    })
}

/// A warning for each cluster quota keyed by who calls and each Listener that takes callers nobody identified,
/// saying what happens to such a caller; none for a key that computes to something there. Quotas in config order,
/// then Listeners in config order. A cluster quota applies by op glob, and which labels an op is exposed on is known
/// only from its contract, so every such Listener counts.
fn cluster_quota_warnings(
    config: &ClusterConfig,
    cel: &CelCompiler,
    anonymous_tenant: Option<String>,
) -> Vec<ConfigWarning> {
    let Some(tenant) = anonymous_tenant else {
        return Vec::new();
    };
    config
        .quotas
        .iter()
        .enumerate()
        .filter_map(|(index, quota)| {
            let clause = cel
                .anonymous_caller_key(quota.key.as_str(), &tenant)
                .warning()?;
            Some((index, quota, clause))
        })
        .flat_map(|(index, quota, clause)| {
            config
                .listeners
                .iter()
                .filter(|listener| !listener.require_client_auth)
                .map(move |listener| ConfigWarning::QuotaKeyAnonymous {
                    index,
                    quota: quota.name.clone(),
                    clause,
                    listener: listener.name.clone(),
                })
        })
        .collect()
}

/// The tenant the cluster's `tenancy.tenant` gives a caller nobody identified, found by evaluating it once with an
/// empty client and user; none where it cannot be compiled or does not resolve, so that no such caller is admitted.
fn anonymous_tenant(tenant: Option<&TenantExpression>) -> Option<String> {
    tenant?
        .resolve(&ClientIdentity::default(), &Attributes::default())
        .ok()
}

/// The rules a contract is checked against under `config`: its policy, listeners and quotas, whether it has a
/// payload encryption provider, and the tenant it gives a caller nobody identified.
pub fn contract_rules(
    config: &ClusterConfig,
    policy: ClusterPolicy,
    cel: CelCompiler,
    tenant: &TenantExpression,
) -> ContractRules {
    ContractRules::new(policy, cel, config.listeners.clone(), config.quotas.clone())
        .with_payload_encryption(config.crypto.payload_encryption.provider != KeyProviderKind::None)
        .with_anonymous_tenant(anonymous_tenant(Some(tenant)))
}

fn structural_problems(config: &ClusterConfig, reading: UserTokens) -> Vec<ConfigProblem> {
    let Err(violations) = config.validate_for(reading) else {
        return Vec::new();
    };
    violations
        .violations()
        .iter()
        .cloned()
        .map(ConfigProblem::Structural)
        .collect()
}

fn control_auth(
    config: &ClusterConfig,
    cel: &CelCompiler,
) -> Result<Option<ControlAuth>, ConfigProblem> {
    let Some(control) = &config.auth.control else {
        return Ok(None);
    };
    let issuers = trusted_issuers(&control.issuers, &JwksConfig::default())?;
    let refresh = refresh_policy(&JwksConfig::default())?;
    Ok(Some(
        ControlAuth::new(
            TokenIssuers::new(issuers, cel, refresh)?
                .with_verified_cache(verified_cache_capacity(config)),
            &control.roles,
            cel,
        )
        .map_err(ConfigProblem::ControlRoles)?,
    ))
}

fn user_tokens(
    config: &ClusterConfig,
    cel: &CelCompiler,
) -> Result<Option<TokenIssuers>, ConfigProblem> {
    let Some(user) = &config.auth.user else {
        return Ok(None);
    };
    let issuers = trusted_issuers(&user.issuers, &user.jwks)?;
    Ok(Some(
        TokenIssuers::new(issuers, cel, refresh_policy(&user.jwks)?)?
            .with_verified_cache(verified_cache_capacity(config)),
    ))
}

fn verified_cache_capacity(config: &ClusterConfig) -> usize {
    usize::try_from(config.auth.token_cache.capacity).unwrap_or(usize::MAX)
}

/// Pairs every configured issuer with the fetcher of its key set. Building a fetcher fetches nothing.
fn trusted_issuers(
    issuers: &[TokenIssuer],
    jwks: &JwksConfig,
) -> Result<Vec<(TokenIssuer, ostrel_auth::client::FetchKeySet)>, ConfigProblem> {
    issuers
        .iter()
        .map(|issuer| {
            let fetcher = HttpJwksFetcher::new(
                JwksSource {
                    issuer: issuer.issuer.clone(),
                    jwks_uri: issuer.jwks_uri.clone(),
                    ca_certificate_pem: None,
                    bearer_token_file: None,
                },
                jwks.fetch_timeout.as_duration(),
            )
            .map_err(ConfigProblem::KeySetFetcher)?;
            Ok((issuer.clone(), fetcher.into_fetch_key_set()))
        })
        .collect()
}

fn federation(config: &ClusterConfig, cel: &CelCompiler) -> Result<Federation, ConfigProblem> {
    let Some(client) = &config.auth.client else {
        return Federation::new(Vec::new(), cel, refresh_policy(&JwksConfig::default())?)
            .map_err(ConfigProblem::Federation);
    };
    let jwks = config
        .auth
        .user
        .as_ref()
        .map_or_else(JwksConfig::default, |user| user.jwks.clone());
    let entries = client
        .federation
        .iter()
        .map(|entry| {
            let fetcher =
                HttpJwksFetcher::for_federation_entry(entry, jwks.fetch_timeout.as_duration())
                    .map_err(ConfigProblem::KeySetFetcher)?;
            Ok((entry.clone(), fetcher.into_fetch_key_set()))
        })
        .collect::<Result<Vec<_>, ConfigProblem>>()?;
    Federation::new(entries, cel, refresh_policy(&jwks)?).map_err(ConfigProblem::Federation)
}

pub(crate) fn refresh_policy(
    jwks: &JwksConfig,
) -> Result<JwksRefreshPolicy, JwksRefreshPolicyError> {
    JwksRefreshPolicy::new(
        jwks.refresh_interval.as_duration(),
        jwks.min_refetch_interval.as_duration(),
    )
}

/// The expressions of the cluster's own layers, which no other component compiles: the quota keys the
/// cluster defines and the `defaults.op_policy` expressions every op inherits.
fn cluster_expression_problems(config: &ClusterConfig, cel: &CelCompiler) -> Vec<ConfigProblem> {
    let defaults = &config.defaults.op_policy;
    let scope = defaults.idempotency.scope.as_ref().map(|scope| {
        (
            "defaults.op_policy.idempotency.scope",
            CelEnvironment::Scope,
            scope,
        )
    });
    let target = defaults.group_selection.target.as_ref().map(|target| {
        (
            "defaults.op_policy.group_selection.target",
            CelEnvironment::GroupTarget(RequestSchema::Unavailable),
            target,
        )
    });
    scope
        .into_iter()
        .chain(target)
        .map(|(key, environment, expression)| (key.to_owned(), environment, expression))
        .chain(config.quotas.iter().enumerate().map(|(index, quota)| {
            (
                format!("quotas[{index}].key"),
                CelEnvironment::QuotaKey(RequestSchema::Unavailable),
                &quota.key,
            )
        }))
        .filter_map(|(key, environment, expression)| {
            cel.compile_config_expression::<String>(environment, expression.as_str())
                .err()
                .map(|source| ConfigProblem::Expression(ExpressionProblem { key, source }))
        })
        .collect()
}

/// Reaches the Backend the config names, which `config check --with-backend` does and nothing else does.
/// Only reachability is checked: the data layout is written by the `ostrel migrate` Job, which runs after
/// the config is applied.
pub async fn reach_backend(
    config: &ClusterConfig,
    source: &SecretSource<'_>,
) -> Result<(), ConfigProblem> {
    let opened = backend::open(&config.backend, source).await?;
    opened
        .backend
        .now()
        .await
        .map(|_at| ())
        .map_err(|error| ConfigProblem::Backend(backend::BackendOpenError::Unmigratable(error)))
}

/// The config file at `path`, checked as `config check` checks it, with everything a node derives from it.
/// `serve`, `migrate` and `config check` all start here.
pub fn checked(
    path: &Path,
    secrets: Secrets,
    source: &SecretSource<'_>,
) -> Result<CheckedConfig, ConfigProblems> {
    CheckedConfig::of(read(path)?, secrets, source)
}

/// `ostrel config check`: everything that can be wrong with the config file at `path`.
pub async fn check(
    path: &Path,
    secrets: Secrets,
    reach: BackendReach,
    source: &SecretSource<'_>,
) -> Result<Vec<ConfigWarning>, ConfigProblems> {
    let checked = checked(path, secrets, source)?;
    if reach == BackendReach::Contact
        && let Err(problem) = reach_backend(&checked.config, source).await
    {
        return Err(ConfigProblems(vec![problem]));
    }
    Ok(checked.warnings)
}

/// Reads and parses the config file, which nothing else can be checked without.
pub fn read(path: &Path) -> Result<ClusterConfig, ConfigProblems> {
    let yaml = std::fs::read_to_string(path).map_err(|source| {
        ConfigProblems(vec![ConfigProblem::Unreadable(LoadError::Read {
            path: path.to_owned(),
            source,
        })])
    })?;
    ClusterConfig::from_yaml(&yaml).map_err(|source| {
        ConfigProblems(vec![ConfigProblem::Unreadable(LoadError::Invalid {
            path: path.to_owned(),
            source,
        })])
    })
}

#[cfg(test)]
#[path = "config_check_test.rs"]
mod config_check_test;
