//! The canonical rendering of the effective config and the hash of it: what two nodes of one config agree
//! on, whatever the build, the order of keys, the spelling of a default or the secrets behind the references.

#[cfg(test)]
mod checks {
    use std::fmt::Write as _;
    use std::path::{Path, PathBuf};

    use ostrel_config::{CanonicalConfig, ClusterConfig, SecretSource};
    use sha2::{Digest as _, Sha256};

    const MINIMAL: &str = "\
cluster:
  name: test
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 0.0.0.0:7700
";

    fn canonical(yaml: &str) -> CanonicalConfig {
        CanonicalConfig::of(&ClusterConfig::from_yaml(yaml).unwrap()).unwrap()
    }

    fn text(canonical: &CanonicalConfig) -> &str {
        std::str::from_utf8(canonical.bytes()).unwrap()
    }

    fn with_clients(digests: &[(&str, &str)]) -> CanonicalConfig {
        let clients: std::collections::BTreeMap<String, String> = digests
            .iter()
            .map(|(id, digest)| ((*id).to_owned(), (*digest).to_owned()))
            .collect();
        CanonicalConfig::of_with_clients(&ClusterConfig::from_yaml(MINIMAL).unwrap(), &clients)
            .unwrap()
    }

    #[test]
    fn a_config_with_no_loaded_clients_has_the_rendering_and_hash_it_always_had() {
        assert_eq!(with_clients(&[]), canonical(MINIMAL));
    }

    #[test]
    fn the_loaded_clients_are_in_the_rendering_by_id_with_their_digests_and_never_more() {
        let rendering = with_clients(&[("b", "sha256:2"), ("a", "sha256:1")]);

        assert!(
            text(&rendering).contains(r#""loaded_clients":{"a":"sha256:1","b":"sha256:2"}"#),
            "{}",
            text(&rendering)
        );
    }

    #[test]
    fn two_nodes_whose_loaded_clients_differ_report_two_hashes_and_equal_ones_one() {
        let one = with_clients(&[("a", "sha256:1")]);

        assert_ne!(one.hash(), with_clients(&[("a", "sha256:2")]).hash());
        assert_ne!(
            one.hash(),
            with_clients(&[("a", "sha256:1"), ("b", "sha256:1")]).hash()
        );
        assert_eq!(one.hash(), with_clients(&[("a", "sha256:1")]).hash());
    }

    #[test]
    fn the_hash_of_a_fixed_config_is_this_digest() {
        assert_eq!(
            canonical(MINIMAL).hash(),
            "sha256:523ebec375b8775d3e3924a4de13a1afe91a36b4a78e2b6db567f5c072bd6642"
        );
    }

    #[test]
    fn the_canonical_bytes_of_default_postgres_notifications_hold_the_effective_listen_connections()
    {
        let canonical = canonical(
            "cluster:\n  name: test\nbackend:\n  kind: postgres\n  postgres:\n    url_env: U\nlisteners:\n  - name: internal\n    kind: grpc\n    bind: 0.0.0.0:7700\n",
        );
        assert!(
            text(&canonical).contains(r#""notifications":{"connections":1,"enabled":true}"#),
            "{}",
            text(&canonical)
        );
    }

    #[test]
    fn the_canonical_bytes_hold_sorted_keys_and_no_insignificant_whitespace() {
        let canonical = canonical(MINIMAL);
        let text = text(&canonical);
        assert!(
            text.starts_with(
                r#"{"audit":{"retention":"7d","store_in_backend":true},"auth":{"authz":{"default_call":"false","#
            ),
            "{text}"
        );
        assert!(
            text.contains(
                r#""cluster":{"name":"test"},"control":{"bind":"0.0.0.0:7790","mcp":{"allow_writes":false,"enabled":true},"#
            ),
            "{text}"
        );
        assert!(
            text.ends_with(
                r#""tenancy":{"tenant":"has(user.tenant) ? user.tenant : (\"tenant\" in client.labels ? client.labels[\"tenant\"] : \"\")"}}"#
            ),
            "{text}"
        );
    }

    #[test]
    fn the_hash_is_the_sha256_of_the_canonical_bytes() {
        let canonical = canonical(MINIMAL);
        let digest = Sha256::digest(canonical.bytes());
        let mut hex = String::new();
        for byte in digest {
            write!(hex, "{byte:02x}").unwrap();
        }
        assert_eq!(canonical.hash(), format!("sha256:{hex}"));
    }

    #[test]
    fn a_different_order_of_keys_gives_the_same_bytes() {
        let reordered = "\
listeners:
  - bind: 0.0.0.0:7700
    kind: grpc
    name: internal
backend:
  kind: memory
cluster:
  name: test
";
        assert_eq!(canonical(reordered), canonical(MINIMAL));
    }

    #[test]
    fn spelling_out_a_default_gives_the_same_bytes() {
        let spelled = format!(
            "{MINIMAL}node:\n  drain_timeout: 30s\nresponders:\n  lease_ttl: 30000ms\ncaps:\n  max_request_bytes: 16777216\n"
        );
        assert_eq!(canonical(&spelled), canonical(MINIMAL));
    }

    #[test]
    fn a_changed_value_gives_other_bytes_and_another_hash() {
        let changed = format!("{MINIMAL}node:\n  drain_timeout: 31s\n");
        assert_ne!(canonical(&changed).hash(), canonical(MINIMAL).hash());
    }

    fn with_redis(reference: &str) -> String {
        format!(
            "cluster:\n  name: test\nbackend:\n  kind: redis\n  redis:\n    {reference}\nlisteners:\n  - name: internal\n    kind: grpc\n    bind: 0.0.0.0:7700\n"
        )
    }

    #[test]
    fn another_environment_variable_name_is_another_hash() {
        assert_ne!(
            canonical(&with_redis("url_env: REDIS_A")).hash(),
            canonical(&with_redis("url_env: REDIS_B")).hash()
        );
    }

    #[test]
    fn a_file_and_an_environment_variable_of_one_name_are_other_hashes() {
        assert_ne!(
            canonical(&with_redis("url_env: SAME")).hash(),
            canonical(&with_redis("url_file: SAME")).hash()
        );
    }

    #[test]
    fn the_value_behind_a_reference_is_not_in_the_hash() {
        let config = ClusterConfig::from_yaml(&with_redis("url_env: REDIS_URL")).unwrap();
        let before = CanonicalConfig::of(&config).unwrap();
        for value in ["redis://one", "redis://two"] {
            let source = |_name: &str| Some(value.into());
            let read = |_path: &Path| Ok(value.as_bytes().to_vec());
            let source = SecretSource {
                env_var: &source,
                read_file: &read,
            };
            for named in config.secret_references() {
                assert_eq!(
                    named.reference.resolve(&source).unwrap().expose_str(),
                    Ok(value)
                );
            }
            assert_eq!(CanonicalConfig::of(&config).unwrap(), before);
        }
    }

    /// A config with a secret behind every key the schema lets hold one, each a file that really holds its
    /// planted value.
    fn planted_secrets_config(directory: &Path) -> (String, Vec<String>, Vec<String>) {
        let keys = [
            "backend.redis.url",
            "backend.redis.sentinel.password",
            "backend.redis.tls.client_cert.key",
            "control.session.cookie_key",
            "auth.client.signing_keys",
            "auth.client.clients[0].methods.client_secret.hash",
            "auth.control.ui.client_secret",
            "crypto.payload_encryption.static.keys",
            "observability.otlp.headers",
        ];
        let mut paths = Vec::new();
        let mut planted = Vec::new();
        for (index, key) in keys.iter().enumerate() {
            let path = directory.join(format!("secret-{index}"));
            let value = format!("planted-secret-value-{index}-of-{key}");
            std::fs::write(&path, &value).unwrap();
            paths.push(path.display().to_string());
            planted.push(value);
        }
        let file = |index: usize| &paths[index];
        let yaml = format!(
            "\
cluster:
  name: test
backend:
  kind: redis
  redis:
    url_file: {url}
    mode: sentinel
    sentinel:
      master_name: primary
      nodes: [\"sentinel-0:26379\"]
      password_file: {sentinel_password}
    tls:
      enabled: true
      client_cert:
        cert_file: /etc/ostrel/redis-client.pem
        key_file: {client_key}
listeners:
  - name: internal
    kind: grpc
    bind: 0.0.0.0:7700
control:
  public_url: https://ostrel.example.com
  session:
    cookie_key_file: {cookie_key}
auth:
  client:
    issuer: https://ostrel.example.com
    signing_keys_file: {signing_keys}
    clients:
      - id: planted
        methods:
          client_secret:
            hash_file: {client_hash}
  control:
    issuers:
      - name: corp
        issuer: https://idp.example.com
        audiences: [ostrel]
    ui:
      issuer: corp
      client_id: ostrel-ui
      client_secret_file: {ui_secret}
crypto:
  payload_encryption:
    provider: static
    static:
      keys_file: {static_keys}
observability:
  otlp:
    endpoint: https://otel.example.com
    headers_file: {otlp_headers}
",
            url = file(0),
            sentinel_password = file(1),
            client_key = file(2),
            cookie_key = file(3),
            signing_keys = file(4),
            client_hash = file(5),
            ui_secret = file(6),
            static_keys = file(7),
            otlp_headers = file(8),
        );
        (yaml, planted, paths)
    }

    const PHC: &str = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$aGFzaGhhc2hoYXNo";

    fn with_inline_hash(phc: &str) -> String {
        format!(
            "\
cluster:
  name: test
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 0.0.0.0:7700
auth:
  client:
    issuer: https://ostrel.example.com
    signing_keys_env: SIGNING
    clients:
      - id: inline
        methods:
          client_secret:
            hash: '{phc}'
"
        )
    }

    #[test]
    fn an_inline_client_secret_hash_is_not_in_the_canonical_bytes_but_its_digest_is() {
        let rendered = canonical(&with_inline_hash(PHC));
        let text = text(&rendered);
        assert!(!text.contains(PHC), "{text}");
        assert!(!text.contains("c2FsdHNhbHQ"), "{text}");
        let mut digest = String::new();
        for byte in Sha256::digest(PHC.as_bytes()) {
            write!(digest, "{byte:02x}").unwrap();
        }
        assert!(
            text.contains(&format!("\"hash\":\"inline:sha256:{digest}\"")),
            "{text}"
        );
    }

    #[test]
    fn another_inline_hash_is_another_config_hash() {
        let other = PHC.replace("aGFzaGhhc2hoYXNo", "b3RoZXJvdGhlcm90aGVy");
        assert_ne!(
            canonical(&with_inline_hash(PHC)).hash(),
            canonical(&with_inline_hash(&other)).hash()
        );
    }

    #[test]
    fn the_rendering_of_an_inline_hash_renders_to_itself() {
        let first = canonical(&with_inline_hash(PHC));
        let marker = text(&first)
            .split("\"hash\":\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .unwrap()
            .to_owned();
        let second = canonical(&with_inline_hash(&marker));
        assert_eq!(text(&second), text(&first));
    }

    #[test]
    fn the_planted_secrets_config_reads_back_equal_from_its_rendering() {
        let directory =
            PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("planted-secrets-round-trip");
        std::fs::create_dir_all(&directory).unwrap();
        let (yaml, _planted, _paths) = planted_secrets_config(&directory);
        let config = ClusterConfig::from_yaml(&yaml).unwrap();
        let rendering = text(&CanonicalConfig::of(&config).unwrap()).to_owned();

        let read_back = ClusterConfig::from_yaml(&rendering)
            .unwrap_or_else(|error| panic!("the rendering does not parse: {error}\n{rendering}"));

        assert_eq!(read_back, config);
    }

    #[test]
    fn no_secret_value_is_in_the_canonical_bytes() {
        let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("planted-secrets");
        std::fs::create_dir_all(&directory).unwrap();
        let (yaml, planted, paths) = planted_secrets_config(&directory);
        let config = ClusterConfig::from_yaml(&yaml).unwrap();

        let keys: Vec<String> = config
            .secret_references()
            .into_iter()
            .map(|named| named.key)
            .collect();
        assert_eq!(
            keys,
            [
                "backend.redis.url",
                "backend.redis.sentinel.password",
                "backend.redis.tls.client_cert.key",
                "control.session.cookie_key",
                "auth.client.signing_keys",
                "auth.client.clients[0].methods.client_secret.hash",
                "auth.control.ui.client_secret",
                "crypto.payload_encryption.static.keys",
                "observability.otlp.headers",
            ]
        );
        for (named, value) in config.secret_references().iter().zip(&planted) {
            let resolved = named.reference.resolve(&SecretSource::PROCESS).unwrap();
            assert_eq!(resolved.expose_str(), Ok(value.as_str()), "{}", named.key);
        }

        let canonical = CanonicalConfig::of(&config).unwrap();
        let rendered = text(&canonical);
        for value in &planted {
            assert!(
                !rendered.contains(value.as_str()),
                "{value} is in {rendered}"
            );
        }
        for path in &paths {
            assert!(
                rendered.contains(path.as_str()),
                "{path} is not in {rendered}"
            );
        }
    }
}
