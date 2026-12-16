use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use aws_sdk_kms::Client;
use aws_sdk_kms::config::http::HttpResponse;
use aws_sdk_kms::config::retry::RetryConfig;
use aws_sdk_kms::config::timeout::TimeoutConfig;
use aws_sdk_kms::error::{DisplayErrorContext, ProvideErrorMetadata, SdkError};
use aws_sdk_kms::primitives::Blob;
use aws_sdk_kms::types::DataKeySpec;
use ostrel_backend::types::{DekId, KeyProviderKind, WrappedDek};

use crate::{DekPlain, DekScope, KeyProvider, ProviderError, ProviderId};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(10);

/// The two requests of KMS a node makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KmsOperation {
    GenerateDataKey,
    Decrypt,
}

impl KmsOperation {
    /// The value of the `operation` label of `ostrel_kms_requests_total`.
    pub const fn label(self) -> &'static str {
        match self {
            Self::GenerateDataKey => "generate_data_key",
            Self::Decrypt => "decrypt",
        }
    }
}

/// How a request of KMS ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KmsOutcome {
    Ok,
    /// KMS asked the node to slow down.
    Throttled,
    /// No answer, or one that says to try again.
    Unavailable,
    /// KMS answered that it will not serve the request.
    Refused,
}

impl KmsOutcome {
    /// The value of the `outcome` label of `ostrel_kms_requests_total`.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Throttled => "throttled",
            Self::Unavailable => "unavailable",
            Self::Refused => "refused",
        }
    }
}

/// One request sent to KMS and how it ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KmsRequest {
    pub operation: KmsOperation,
    pub outcome: KmsOutcome,
}

/// Told of every request the provider sends, each attempt once.
pub type KmsRequestSink = Arc<dyn Fn(KmsRequest) + Send + Sync>;

/// What the provider asks KMS to use: the cluster name for the encryption context, the key of the cluster and
/// the keys of tenants that have one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AwsKmsSettings {
    pub cluster: String,
    pub key_id: String,
    pub tenant_keys: BTreeMap<String, String>,
}

impl AwsKmsSettings {
    /// Whether the tenant of `scope` has a KMS key of its own, which its operator can disable.
    pub fn is_tenant_keyed(&self, scope: &DekScope) -> bool {
        self.tenant_keys.contains_key(scope.tenant())
    }

    fn key_for(&self, scope: &DekScope) -> &str {
        self.tenant_keys.get(scope.tenant()).unwrap_or(&self.key_id)
    }

    fn context_of(&self, scope: &DekScope) -> HashMap<String, String> {
        HashMap::from([
            ("ostrel:cluster".to_owned(), self.cluster.clone()),
            ("ostrel:tenant".to_owned(), scope.tenant().to_owned()),
            ("ostrel:op".to_owned(), scope.op().to_owned()),
        ])
    }
}

/// A key provider whose DEKs KMS generates and wraps. A request is sent once: when to ask again, and for how
/// long, is the caller's, which knows the call's deadline.
pub struct AwsKmsKeyProvider {
    client: Client,
    settings: AwsKmsSettings,
    on_request: KmsRequestSink,
}

impl AwsKmsKeyProvider {
    /// A provider over `client` with the SDK's own retries off and its waits bounded.
    pub fn new(client: &Client, settings: AwsKmsSettings, on_request: KmsRequestSink) -> Self {
        let config = client
            .config()
            .to_builder()
            .retry_config(RetryConfig::disabled())
            .timeout_config(
                TimeoutConfig::builder()
                    .connect_timeout(CONNECT_TIMEOUT)
                    .operation_attempt_timeout(ATTEMPT_TIMEOUT)
                    .build(),
            )
            .build();
        Self {
            client: Client::from_conf(config),
            settings,
            on_request,
        }
    }

    /// The same provider with its requests given up on after `attempt` instead of the default.
    #[must_use]
    pub fn with_attempt_timeout(self, attempt: Duration) -> Self {
        let config = self
            .client
            .config()
            .to_builder()
            .timeout_config(
                TimeoutConfig::builder()
                    .connect_timeout(CONNECT_TIMEOUT)
                    .operation_attempt_timeout(attempt)
                    .build(),
            )
            .build();
        Self {
            client: Client::from_conf(config),
            ..self
        }
    }

    /// A provider whose credentials come from the AWS default chain (EKS Pod Identity, IRSA, the environment)
    /// and whose region is `region`, or the chain's when it is `None`.
    pub async fn from_default_chain(
        region: Option<String>,
        settings: AwsKmsSettings,
        on_request: KmsRequestSink,
    ) -> Self {
        let mut loader = aws_config::defaults(aws_config::BehaviorVersion::latest());
        if let Some(region) = region {
            loader = loader.region(aws_config::Region::new(region));
        }
        Self::new(&Client::new(&loader.load().await), settings, on_request)
    }

    fn report<T, E>(
        &self,
        operation: KmsOperation,
        sent: Result<T, SdkError<E, HttpResponse>>,
    ) -> Result<T, ProviderError>
    where
        E: ProvideErrorMetadata + std::error::Error + Send + Sync + 'static,
    {
        let (outcome, result) = match sent {
            Ok(answer) => (KmsOutcome::Ok, Ok(answer)),
            Err(failure) => {
                let (outcome, failure) = classify(&failure);
                (outcome, Err(failure))
            }
        };
        (self.on_request)(KmsRequest { operation, outcome });
        result
    }
}

/// How a failed request ended, and the error it is to the lifecycle.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "the SDK's error type is non-exhaustive, and a kind it adds that is neither a service error nor a transport one cannot be asked again"
)]
fn classify<E>(failure: &SdkError<E, HttpResponse>) -> (KmsOutcome, ProviderError)
where
    E: ProvideErrorMetadata + std::error::Error + Send + Sync + 'static,
{
    match failure {
        SdkError::ServiceError(_) => {
            let code = failure.code().unwrap_or("Unknown");
            let reason = format!("{code}: {}", failure.message().unwrap_or("no message"));
            let status = failure.raw_response().map(|raw| raw.status().as_u16());
            let outcome = outcome_of_code(code, status);
            let error = if outcome == KmsOutcome::Refused {
                ProviderError::Refused { reason }
            } else {
                ProviderError::Unavailable { reason }
            };
            (outcome, error)
        }
        SdkError::TimeoutError(_) | SdkError::DispatchFailure(_) | SdkError::ResponseError(_) => (
            KmsOutcome::Unavailable,
            ProviderError::Unavailable {
                reason: DisplayErrorContext(failure).to_string(),
            },
        ),
        _unbuildable => (
            KmsOutcome::Refused,
            ProviderError::Refused {
                reason: DisplayErrorContext(failure).to_string(),
            },
        ),
    }
}

/// What an error KMS answered with means: only the codes and statuses that say to try again are not a refusal.
/// A credential that expired, one KMS does not know, a signature a skewed clock spoils and an access denied
/// are asked again: KMS answers all four with the same codes whether the credentials are churning or the key
/// policy denies them for good, and asking again never weakens a delivery while a refusal ends calls.
fn outcome_of_code(code: &str, status: Option<u16>) -> KmsOutcome {
    match code {
        "ThrottlingException" | "RequestLimitExceeded" => KmsOutcome::Throttled,
        "KMSInternalException"
        | "DependencyTimeoutException"
        | "KeyUnavailableException"
        | "ExpiredTokenException"
        | "UnrecognizedClientException"
        | "InvalidSignatureException"
        | "AccessDeniedException" => KmsOutcome::Unavailable,
        _other if status.is_some_and(|status| status >= 500) => KmsOutcome::Unavailable,
        _other => KmsOutcome::Refused,
    }
}

fn plain_of(bytes: &[u8]) -> Result<DekPlain, ProviderError> {
    <[u8; DekPlain::LEN]>::try_from(bytes)
        .map(DekPlain::from_bytes)
        .map_err(|_wrong| ProviderError::Refused {
            reason: format!(
                "KMS returned a key of {} bytes, not {}",
                bytes.len(),
                DekPlain::LEN
            ),
        })
}

#[async_trait]
impl KeyProvider for AwsKmsKeyProvider {
    fn id(&self) -> u8 {
        ProviderId::AwsKms.as_u8()
    }

    async fn new_dek(&self, scope: &DekScope) -> Result<(DekPlain, WrappedDek), ProviderError> {
        let key_id = self.settings.key_for(scope);
        let context = self.settings.context_of(scope);
        let sent = self
            .client
            .generate_data_key()
            .key_id(key_id)
            .key_spec(DataKeySpec::Aes256)
            .set_encryption_context(Some(context.clone()))
            .send()
            .await;
        let made = self.report(KmsOperation::GenerateDataKey, sent)?;
        let plain = made
            .plaintext()
            .ok_or_else(|| ProviderError::Refused {
                reason: "KMS answered without a key".to_owned(),
            })
            .and_then(|blob| plain_of(blob.as_ref()))?;
        let wrapped_key = made
            .ciphertext_blob()
            .ok_or_else(|| ProviderError::Refused {
                reason: "KMS answered without a wrapped key".to_owned(),
            })?
            .as_ref()
            .to_vec();
        let wrapped = WrappedDek {
            dek_id: DekId::generate().to_string(),
            provider: KeyProviderKind::AwsKms as i32,
            master_key_id: made.key_id().unwrap_or(key_id).to_owned(),
            wrapped_key,
            encryption_context: context,
            tenant: scope.tenant().to_owned(),
            op: scope.op().to_owned(),
            created_at_unix_us: 0,
            expires_at_unix_us: 0,
        };
        Ok((plain, wrapped))
    }

    async fn unwrap(&self, w: &WrappedDek) -> Result<DekPlain, ProviderError> {
        if w.provider != KeyProviderKind::AwsKms as i32 {
            return Err(ProviderError::WrongProvider {
                dek_id: w.dek_id.clone(),
                found: w.provider,
            });
        }
        let sent = self
            .client
            .decrypt()
            .ciphertext_blob(Blob::new(w.wrapped_key.clone()))
            .key_id(&w.master_key_id)
            .set_encryption_context(Some(w.encryption_context.clone()))
            .send()
            .await;
        let opened = self.report(KmsOperation::Decrypt, sent)?;
        opened
            .plaintext()
            .ok_or_else(|| ProviderError::Refused {
                reason: "KMS answered without a key".to_owned(),
            })
            .and_then(|blob| plain_of(blob.as_ref()))
    }
}

#[cfg(test)]
#[path = "aws_kms_test.rs"]
mod aws_kms_test;
