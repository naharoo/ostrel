use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::ffi::OsString;

use std::time::Duration;

use super::*;

/// An environment a test programs: the variables it sets and the files it projects.
#[derive(Default)]
struct FakeEnvironment {
    vars: BTreeMap<String, OsString>,
    files: BTreeSet<PathBuf>,
    contents: BTreeMap<PathBuf, String>,
}

impl FakeEnvironment {
    fn with(mut self, key: &str, value: &str) -> Self {
        self.vars.insert(key.to_owned(), OsString::from(value));
        self
    }

    fn projecting(mut self, path: &str) -> Self {
        self.files.insert(PathBuf::from(path));
        self
    }

    /// A file holding text, which exists and can be read.
    fn holding(mut self, path: &str, contents: &str) -> Self {
        self.contents
            .insert(PathBuf::from(path), contents.to_owned());
        self
    }

    fn resolve(&self, settings: &Settings) -> Result<Config, ConfigError> {
        let var = |key: &str| self.vars.get(key).cloned();
        let file_exists = |path: &Path| self.files.contains(path);
        let read_file = |path: &Path| {
            self.contents
                .get(path)
                .cloned()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        };
        settings.resolve(&Environment {
            var: &var,
            file_exists: &file_exists,
            read_file: &read_file,
        })
    }
}

/// An environment that authenticates with a secret, so a test about another setting needs no credentials of
/// its own.
fn with_a_secret() -> FakeEnvironment {
    FakeEnvironment::default()
        .with("OSTREL_ENDPOINT", "http://ostrel.ostrel.svc:7700")
        .with("OSTREL_AUTH", "client_secret")
        .with("OSTREL_CLIENT_ID", "legacy-batch")
        .with("OSTREL_CLIENT_SECRET", "s3cr3t")
}

fn endpoint(text: &str) -> Endpoint {
    text.parse().expect("the test's own endpoint parses")
}

fn client_id(text: &str) -> ClientId {
    text.parse().expect("the test's own client id parses")
}

fn client_secret(text: &str) -> ClientSecret {
    ClientSecret::try_from(text.to_owned()).expect("the test's own secret is not empty")
}

#[test]
fn the_endpoint_comes_from_the_environment() -> Result<(), ConfigError> {
    let config = with_a_secret().resolve(&Settings::default())?;

    assert_eq!(config.endpoint, endpoint("http://ostrel.ostrel.svc:7700"));
    Ok(())
}

#[test]
fn the_token_endpoint_defaults_to_the_endpoint_serving_it() -> Result<(), ConfigError> {
    let config = with_a_secret().resolve(&Settings::default())?;

    assert_eq!(
        config.token_endpoint,
        endpoint("http://ostrel.ostrel.svc:7700/oauth2/token")
    );
    Ok(())
}

#[test]
fn the_token_endpoint_of_an_endpoint_with_a_path_keeps_the_path() -> Result<(), ConfigError> {
    let config = with_a_secret()
        .with("OSTREL_ENDPOINT", "https://acme.example.com/ostrel/")
        .resolve(&Settings::default())?;

    assert_eq!(
        config.token_endpoint,
        endpoint("https://acme.example.com/ostrel/oauth2/token")
    );
    Ok(())
}

#[test]
fn the_token_endpoint_of_the_environment_replaces_the_default() -> Result<(), ConfigError> {
    let config = with_a_secret()
        .with("OSTREL_TOKEN_ENDPOINT", "https://tokens.acme.com/issue")
        .resolve(&Settings::default())?;

    assert_eq!(
        config.token_endpoint,
        endpoint("https://tokens.acme.com/issue")
    );
    Ok(())
}

#[test]
fn an_unset_endpoint_is_rejected() {
    let environment = FakeEnvironment::default().with("OSTREL_AUTH", "client_secret");

    assert_eq!(
        environment.resolve(&Settings::default()),
        Err(ConfigError::EndpointMissing)
    );
}

#[test]
fn a_setting_that_is_set_to_nothing_is_rejected() {
    let environment = with_a_secret().with("OSTREL_ENDPOINT", "");

    assert_eq!(
        environment.resolve(&Settings::default()),
        Err(ConfigError::Empty {
            key: "OSTREL_ENDPOINT"
        })
    );
}

#[test]
fn a_setting_that_is_not_text_is_rejected() {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt as _;

        let mut environment = with_a_secret();
        environment
            .vars
            .insert("OSTREL_ENDPOINT".to_owned(), OsString::from_vec(vec![0xff]));

        assert_eq!(
            environment.resolve(&Settings::default()),
            Err(ConfigError::NotUnicode {
                key: "OSTREL_ENDPOINT"
            })
        );
    }
}

#[test]
fn an_endpoint_without_a_scheme_is_rejected() {
    assert_eq!(
        with_a_secret()
            .with("OSTREL_ENDPOINT", "ostrel.ostrel.svc:7700")
            .resolve(&Settings::default()),
        Err(ConfigError::MalformedEndpoint {
            key: "OSTREL_ENDPOINT",
            error: EndpointError::SchemeMissing
        })
    );
}

#[test]
fn an_endpoint_of_a_scheme_that_is_not_http_is_rejected() {
    assert_eq!(
        with_a_secret()
            .with("OSTREL_ENDPOINT", "grpc://ostrel.ostrel.svc:7700")
            .resolve(&Settings::default()),
        Err(ConfigError::MalformedEndpoint {
            key: "OSTREL_ENDPOINT",
            error: EndpointError::SchemeUnknown {
                scheme: "grpc".to_owned()
            }
        })
    );
}

#[test]
fn an_endpoint_without_a_host_is_rejected() {
    assert_eq!(
        with_a_secret()
            .with("OSTREL_ENDPOINT", "http://:7700")
            .resolve(&Settings::default()),
        Err(ConfigError::MalformedEndpoint {
            key: "OSTREL_ENDPOINT",
            error: EndpointError::HostMissing
        })
    );
}

#[test]
fn an_endpoint_that_is_no_uri_is_rejected() {
    assert_eq!(
        "http://ostrel ostrel.svc".parse::<Endpoint>(),
        Err(EndpointError::Malformed)
    );
}

#[test]
fn an_endpoint_that_is_nothing_is_rejected() {
    assert_eq!("".parse::<Endpoint>(), Err(EndpointError::Empty));
}

#[test]
fn an_https_endpoint_is_the_one_whose_certificate_is_verified() -> Result<(), EndpointError> {
    assert!("https://acme.example.com".parse::<Endpoint>()?.is_tls());
    assert!(!"http://acme.example.com".parse::<Endpoint>()?.is_tls());
    Ok(())
}

#[test]
fn federation_is_the_method_of_a_client_whose_assertion_is_projected() -> Result<(), ConfigError> {
    let config = FakeEnvironment::default()
        .with("OSTREL_ENDPOINT", "http://ostrel.ostrel.svc:7700")
        .projecting("/var/run/secrets/ostrel/token")
        .resolve(&Settings::default())?;

    assert_eq!(
        config.credentials,
        Credentials::Federation {
            assertion_file: PathBuf::from("/var/run/secrets/ostrel/token"),
            client_id: None,
        }
    );
    Ok(())
}

#[test]
fn a_client_with_neither_a_method_nor_a_projected_assertion_is_rejected() {
    let environment =
        FakeEnvironment::default().with("OSTREL_ENDPOINT", "http://ostrel.ostrel.svc:7700");

    assert_eq!(
        environment.resolve(&Settings::default()),
        Err(ConfigError::NoAuthMethod {
            assertion_file: PathBuf::from("/var/run/secrets/ostrel/token")
        })
    );
}

#[test]
fn the_assertion_file_of_the_environment_replaces_the_projected_default() -> Result<(), ConfigError>
{
    let config = FakeEnvironment::default()
        .with("OSTREL_ENDPOINT", "http://ostrel.ostrel.svc:7700")
        .with("OSTREL_CLIENT_ASSERTION_FILE", "/secrets/assertion")
        .projecting("/secrets/assertion")
        .resolve(&Settings::default())?;

    assert_eq!(
        config.credentials,
        Credentials::Federation {
            assertion_file: PathBuf::from("/secrets/assertion"),
            client_id: None,
        }
    );
    Ok(())
}

#[test]
fn a_named_federation_method_needs_no_assertion_yet() -> Result<(), ConfigError> {
    let config = FakeEnvironment::default()
        .with("OSTREL_ENDPOINT", "http://ostrel.ostrel.svc:7700")
        .with("OSTREL_AUTH", "federation")
        .resolve(&Settings::default())?;

    assert_eq!(
        config.credentials,
        Credentials::Federation {
            assertion_file: PathBuf::from("/var/run/secrets/ostrel/token"),
            client_id: None,
        }
    );
    Ok(())
}

#[test]
fn a_federated_client_may_name_its_own_id() -> Result<(), ConfigError> {
    let config = FakeEnvironment::default()
        .with("OSTREL_ENDPOINT", "http://ostrel.ostrel.svc:7700")
        .with("OSTREL_AUTH", "federation")
        .with("OSTREL_CLIENT_ID", "system:serviceaccount:payments:billing")
        .resolve(&Settings::default())?;

    assert_eq!(
        config.credentials,
        Credentials::Federation {
            assertion_file: PathBuf::from("/var/run/secrets/ostrel/token"),
            client_id: Some(client_id("system:serviceaccount:payments:billing")),
        }
    );
    Ok(())
}

#[test]
fn a_client_secret_comes_with_the_client_id_it_belongs_to() -> Result<(), ConfigError> {
    let config = with_a_secret().resolve(&Settings::default())?;

    assert_eq!(
        config.credentials,
        Credentials::ClientSecret {
            client_id: client_id("legacy-batch"),
            secret: client_secret("s3cr3t"),
        }
    );
    Ok(())
}

#[test]
fn a_client_secret_method_without_a_client_id_is_rejected() {
    let environment = FakeEnvironment::default()
        .with("OSTREL_ENDPOINT", "http://ostrel.ostrel.svc:7700")
        .with("OSTREL_AUTH", "client_secret")
        .with("OSTREL_CLIENT_SECRET", "s3cr3t");

    assert_eq!(
        environment.resolve(&Settings::default()),
        Err(ConfigError::ClientIdMissing)
    );
}

#[test]
fn a_client_secret_method_without_a_secret_is_rejected() {
    let environment = FakeEnvironment::default()
        .with("OSTREL_ENDPOINT", "http://ostrel.ostrel.svc:7700")
        .with("OSTREL_AUTH", "client_secret")
        .with("OSTREL_CLIENT_ID", "legacy-batch");

    assert_eq!(
        environment.resolve(&Settings::default()),
        Err(ConfigError::ClientSecretMissing)
    );
}

fn signing_jwk() -> String {
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    let pair = Ed25519KeyPair::from_seed_unchecked(&[3; 32]).expect("a seed of 32 bytes is a key");
    serde_json::json!({
        "kty": "OKP", "crv": "Ed25519", "kid": "pk-1",
        "x": URL_SAFE_NO_PAD.encode(pair.public_key().as_ref()),
        "d": URL_SAFE_NO_PAD.encode([3u8; 32]),
    })
    .to_string()
}

fn the_key() -> PrivateKey {
    PrivateKey::from_jwk(&signing_jwk()).expect("the test's own key is usable")
}

/// An environment of a client that authenticates with a key it has not been given yet.
fn signing_environment() -> FakeEnvironment {
    FakeEnvironment::default()
        .with("OSTREL_ENDPOINT", "http://ostrel.ostrel.svc:7700")
        .with("OSTREL_AUTH", "private_key_jwt")
        .with("OSTREL_CLIENT_ID", "partner-gateway")
}

fn partner_gateway() -> ClientId {
    "partner-gateway".parse().expect("the test's own client id")
}

#[test]
fn a_private_key_client_reads_its_key_from_an_environment_variable() {
    let environment = signing_environment().with("OSTREL_PRIVATE_KEY", &signing_jwk());

    assert_eq!(
        environment
            .resolve(&Settings::default())
            .map(|config| config.credentials),
        Ok(Credentials::PrivateKeyJwt {
            client_id: partner_gateway(),
            key: the_key(),
        })
    );
}

#[test]
fn a_private_key_client_reads_its_key_from_a_file() {
    let environment = signing_environment()
        .with("OSTREL_PRIVATE_KEY_FILE", "/secrets/key.jwk")
        .holding("/secrets/key.jwk", &signing_jwk());

    assert_eq!(
        environment
            .resolve(&Settings::default())
            .map(|config| config.credentials),
        Ok(Credentials::PrivateKeyJwt {
            client_id: partner_gateway(),
            key: the_key(),
        })
    );
}

#[test]
fn a_key_given_in_code_wins_over_the_environment() {
    let environment = signing_environment().with("OSTREL_PRIVATE_KEY", "not a key");
    let settings = Settings {
        private_key: Some(the_key()),
        ..Settings::default()
    };

    assert_eq!(
        environment
            .resolve(&settings)
            .map(|config| config.credentials),
        Ok(Credentials::PrivateKeyJwt {
            client_id: partner_gateway(),
            key: the_key(),
        })
    );
}

#[test]
fn a_key_file_given_in_code_wins_over_the_environment() {
    let environment = signing_environment()
        .with("OSTREL_PRIVATE_KEY_FILE", "/secrets/other.jwk")
        .holding("/secrets/key.jwk", &signing_jwk());
    let settings = Settings {
        private_key_file: Some(PathBuf::from("/secrets/key.jwk")),
        ..Settings::default()
    };

    assert_eq!(
        environment
            .resolve(&settings)
            .map(|config| config.credentials),
        Ok(Credentials::PrivateKeyJwt {
            client_id: partner_gateway(),
            key: the_key(),
        })
    );
}

#[test]
fn a_key_id_names_the_key_in_the_assertions_it_signs() {
    let environment = signing_environment()
        .with("OSTREL_PRIVATE_KEY", &signing_jwk())
        .with("OSTREL_KEY_ID", "rotated-2");

    assert_eq!(
        environment
            .resolve(&Settings::default())
            .map(|config| config.credentials),
        Ok(Credentials::PrivateKeyJwt {
            client_id: partner_gateway(),
            key: the_key().with_key_id("rotated-2".to_owned()),
        })
    );
}

#[test]
fn a_private_key_client_with_no_key_is_refused() {
    assert_eq!(
        signing_environment().resolve(&Settings::default()),
        Err(ConfigError::PrivateKeyMissing)
    );
}

#[test]
fn a_private_key_client_with_a_key_in_a_variable_and_in_a_file_is_refused() {
    let environment = signing_environment()
        .with("OSTREL_PRIVATE_KEY", &signing_jwk())
        .with("OSTREL_PRIVATE_KEY_FILE", "/secrets/key.jwk")
        .holding("/secrets/key.jwk", &signing_jwk());

    assert_eq!(
        environment.resolve(&Settings::default()),
        Err(ConfigError::PrivateKeyTwice)
    );
}

#[test]
fn a_key_file_that_cannot_be_read_is_reported_with_the_file_and_the_reason() {
    let environment = signing_environment().with("OSTREL_PRIVATE_KEY_FILE", "/secrets/key.jwk");

    assert_eq!(
        environment.resolve(&Settings::default()),
        Err(ConfigError::PrivateKeyFileUnreadable {
            path: PathBuf::from("/secrets/key.jwk"),
            kind: io::ErrorKind::NotFound,
        })
    );
}

#[test]
fn a_key_in_a_variable_that_is_no_jwk_is_reported_with_the_variable() {
    let environment = signing_environment().with("OSTREL_PRIVATE_KEY", "not a key");

    assert_eq!(
        environment.resolve(&Settings::default()),
        Err(ConfigError::PrivateKeyMalformed {
            origin: "`OSTREL_PRIVATE_KEY`".to_owned(),
            error: PrivateKeyError::NotJson,
        })
    );
}

#[test]
fn a_key_in_a_file_that_is_no_jwk_is_reported_with_the_file() {
    let environment = signing_environment()
        .with("OSTREL_PRIVATE_KEY_FILE", "/secrets/key.jwk")
        .holding("/secrets/key.jwk", "{}");

    assert_eq!(
        environment.resolve(&Settings::default()),
        Err(ConfigError::PrivateKeyMalformed {
            origin: "`/secrets/key.jwk`".to_owned(),
            error: PrivateKeyError::MissingMember { member: "kty" },
        })
    );
}

#[test]
fn a_key_variable_set_to_nothing_is_a_mistake() {
    let environment = signing_environment().with("OSTREL_PRIVATE_KEY", "");

    assert_eq!(
        environment.resolve(&Settings::default()),
        Err(ConfigError::Empty {
            key: "OSTREL_PRIVATE_KEY"
        })
    );
}

#[test]
fn a_private_key_client_needs_the_id_of_the_client_it_belongs_to() {
    let mut environment = signing_environment().with("OSTREL_PRIVATE_KEY", &signing_jwk());
    environment.vars.remove("OSTREL_CLIENT_ID");

    assert_eq!(
        environment.resolve(&Settings::default()),
        Err(ConfigError::ClientIdMissing)
    );
}

#[test]
fn a_configuration_prints_nothing_of_the_key_it_holds() {
    let environment = signing_environment().with("OSTREL_PRIVATE_KEY", &signing_jwk());
    let config = environment
        .resolve(&Settings::default())
        .expect("a configuration");

    let printed = format!("{config:?}");

    assert!(printed.contains("PrivateKey(<redacted>)"), "{printed}");
    assert!(!printed.contains(&signing_jwk()), "{printed}");
}

#[test]
fn an_auth_method_that_names_nothing_is_rejected() {
    let environment = FakeEnvironment::default()
        .with("OSTREL_ENDPOINT", "http://ostrel.ostrel.svc:7700")
        .with("OSTREL_AUTH", "mtls");

    assert_eq!(
        environment.resolve(&Settings::default()),
        Err(ConfigError::UnknownAuthMethod(UnknownAuthMethod {
            value: "mtls".to_owned()
        }))
    );
}

#[test]
fn the_certificate_authority_comes_from_the_environment() -> Result<(), ConfigError> {
    let config = with_a_secret()
        .with("OSTREL_TLS_CA_FILE", "/etc/ssl/ostrel-ca.pem")
        .resolve(&Settings::default())?;

    assert_eq!(
        config.certificate_authority,
        Some(PathBuf::from("/etc/ssl/ostrel-ca.pem"))
    );
    Ok(())
}

#[test]
fn a_client_verifies_with_the_system_roots_when_no_authority_is_named() -> Result<(), ConfigError> {
    let config = with_a_secret().resolve(&Settings::default())?;

    assert_eq!(config.certificate_authority, None);
    Ok(())
}

#[test]
fn every_setting_of_the_environment_loses_to_the_one_given_in_code() -> Result<(), ConfigError> {
    let settings = Settings {
        endpoint: Some(endpoint("https://chosen.acme.com:8443")),
        token_endpoint: Some(endpoint("https://chosen.acme.com:8443/tokens")),
        auth: Some(AuthMethod::Federation),
        client_assertion_file: Some(PathBuf::from("/chosen/assertion")),
        client_id: Some(client_id("chosen-client")),
        client_secret: None,
        private_key: None,
        private_key_file: None,
        key_id: None,
        certificate_authority: Some(PathBuf::from("/chosen/ca.pem")),
        bounds: Some(Bounds::default().attempt(Duration::from_secs(3))),
    };

    let config = with_a_secret()
        .with("OSTREL_TLS_CA_FILE", "/etc/ssl/ostrel-ca.pem")
        .with("OSTREL_CLIENT_ASSERTION_FILE", "/env/assertion")
        .resolve(&settings)?;

    assert_eq!(config.endpoint, endpoint("https://chosen.acme.com:8443"));
    assert_eq!(
        config.token_endpoint,
        endpoint("https://chosen.acme.com:8443/tokens")
    );
    assert_eq!(
        config.credentials,
        Credentials::Federation {
            assertion_file: PathBuf::from("/chosen/assertion"),
            client_id: Some(client_id("chosen-client")),
        }
    );
    assert_eq!(
        config.certificate_authority,
        Some(PathBuf::from("/chosen/ca.pem"))
    );
    assert_eq!(
        config.bounds,
        Bounds::default().attempt(Duration::from_secs(3)),
        "the bounds given in code are the client's"
    );
    Ok(())
}

#[test]
fn a_secret_given_in_code_authenticates_without_an_environment() -> Result<(), ConfigError> {
    let settings = Settings {
        endpoint: Some(endpoint("http://ostrel.ostrel.svc:7700")),
        auth: Some(AuthMethod::ClientSecret),
        client_id: Some(client_id("legacy-batch")),
        client_secret: Some(client_secret("s3cr3t")),
        ..Settings::default()
    };

    let config = FakeEnvironment::default().resolve(&settings)?;

    assert_eq!(
        config.credentials,
        Credentials::ClientSecret {
            client_id: client_id("legacy-batch"),
            secret: client_secret("s3cr3t"),
        }
    );
    Ok(())
}

#[test]
fn a_client_id_that_is_nothing_is_rejected() {
    assert_eq!("".parse::<ClientId>(), Err(ClientIdError::Empty));
}

#[test]
fn a_client_id_with_whitespace_in_it_is_rejected() {
    assert_eq!(
        "legacy batch".parse::<ClientId>(),
        Err(ClientIdError::ContainsWhitespace)
    );
}

#[test]
fn a_client_secret_that_is_nothing_is_rejected() {
    assert_eq!(
        ClientSecret::try_from(String::new()),
        Err(ClientSecretError::Empty)
    );
}

#[test]
fn a_client_secret_never_prints_itself() -> Result<(), ClientSecretError> {
    let secret = ClientSecret::try_from("s3cr3t".to_owned())?;

    assert_eq!(format!("{secret:?}"), "ClientSecret(<redacted>)");
    Ok(())
}

#[test]
fn credentials_never_print_the_secret_they_carry() -> Result<(), ConfigError> {
    let config = with_a_secret().resolve(&Settings::default())?;

    assert!(
        !format!("{config:?}").contains("s3cr3t"),
        "a configuration that printed its secret was {config:?}"
    );
    Ok(())
}

#[test]
fn an_auth_method_reads_back_the_name_it_was_named_by() -> Result<(), UnknownAuthMethod> {
    for (name, method) in [
        ("federation", AuthMethod::Federation),
        ("client_secret", AuthMethod::ClientSecret),
        ("private_key_jwt", AuthMethod::PrivateKeyJwt),
    ] {
        assert_eq!(name.parse::<AuthMethod>()?, method);
        assert_eq!(method.as_str(), name);
        assert_eq!(method.to_string(), name);
    }
    Ok(())
}

#[test]
fn an_unknown_auth_method_names_every_method_there_is() {
    let error = "mtls".parse::<AuthMethod>().unwrap_err();

    assert_eq!(
        error.to_string(),
        "is `mtls`, which is no client authentication method; use `federation`, `client_secret` or `private_key_jwt`"
    );
}

#[test]
fn a_client_id_of_the_environment_that_is_no_client_id_is_rejected() {
    let environment = FakeEnvironment::default()
        .with("OSTREL_ENDPOINT", "http://ostrel.ostrel.svc:7700")
        .with("OSTREL_AUTH", "client_secret")
        .with("OSTREL_CLIENT_ID", "legacy batch")
        .with("OSTREL_CLIENT_SECRET", "s3cr3t");

    assert_eq!(
        environment.resolve(&Settings::default()),
        Err(ConfigError::MalformedClientId {
            key: "OSTREL_CLIENT_ID",
            error: ClientIdError::ContainsWhitespace
        })
    );
}

#[test]
fn a_client_id_reads_back_the_text_it_was_parsed_from() {
    let parsed = client_id("legacy-batch");

    assert_eq!(parsed.as_str(), "legacy-batch");
    assert_eq!(parsed.to_string(), "legacy-batch");
}

#[test]
fn an_endpoint_reads_back_the_uri_it_was_parsed_from() {
    let parsed = endpoint("http://ostrel.ostrel.svc:7700");

    assert_eq!(parsed.as_str(), "http://ostrel.ostrel.svc:7700/");
    assert_eq!(parsed.to_string(), "http://ostrel.ostrel.svc:7700/");
}

#[test]
fn a_client_secret_is_exposed_only_where_it_is_asked_for() {
    assert_eq!(client_secret("s3cr3t").expose(), "s3cr3t");
}

#[test]
fn a_process_with_no_endpoint_in_its_environment_configures_no_client() {
    assert_eq!(Config::from_env(), Err(ConfigError::EndpointMissing));
}

#[test]
fn the_process_environment_reads_the_variables_and_the_files_of_this_process() {
    assert_eq!((Environment::PROCESS.var)("OSTREL_ENDPOINT"), None);
    assert!((Environment::PROCESS.file_exists)(Path::new(env!(
        "CARGO_MANIFEST_PATH"
    ))));
    assert!(!(Environment::PROCESS.file_exists)(Path::new(
        "/var/run/secrets/ostrel/token"
    )));
}

fn secret_credentials() -> Credentials {
    Credentials::ClientSecret {
        client_id: client_id("billing"),
        secret: client_secret("hunter2"),
    }
}

#[test]
fn a_config_built_in_code_asks_the_endpoint_for_tokens_and_has_no_certificate_authority() {
    let config = Config::new(
        endpoint("https://ostrel.example:7700"),
        secret_credentials(),
    );

    assert_eq!(
        config,
        Config {
            endpoint: endpoint("https://ostrel.example:7700"),
            token_endpoint: endpoint("https://ostrel.example:7700/oauth2/token"),
            credentials: secret_credentials(),
            certificate_authority: None,
            bounds: Bounds::default(),
        }
    );
}

#[test]
fn a_token_endpoint_given_in_code_replaces_the_default() {
    let config = Config::new(
        endpoint("https://ostrel.example:7700"),
        secret_credentials(),
    )
    .with_token_endpoint(endpoint("https://issuer.example/token"));

    assert_eq!(config.endpoint, endpoint("https://ostrel.example:7700"));
    assert_eq!(
        config.token_endpoint,
        endpoint("https://issuer.example/token")
    );
}

#[test]
fn a_certificate_authority_given_in_code_is_kept() {
    let config = Config::new(
        endpoint("https://ostrel.example:7700"),
        secret_credentials(),
    )
    .with_certificate_authority(PathBuf::from("/etc/ostrel/ca.pem"));

    assert_eq!(
        config.certificate_authority,
        Some(PathBuf::from("/etc/ostrel/ca.pem"))
    );
    assert_eq!(
        config.token_endpoint,
        endpoint("https://ostrel.example:7700/oauth2/token")
    );
}

#[test]
fn bounds_that_cannot_hold_are_refused_when_the_configuration_is_resolved() {
    let settings = Settings {
        bounds: Some(Bounds::default().attempt(Duration::ZERO)),
        ..Settings::default()
    };

    assert_eq!(
        with_a_secret().resolve(&settings),
        Err(ConfigError::Bounds(BoundsError::Nothing {
            bound: "attempt"
        }))
    );
}
