package io.github.naharoo.ostrel.sdk;

import java.io.IOException;
import java.nio.file.Path;
import java.util.Optional;

/**
 * The settings given in code, each winning over the environment variable of the same setting.
 *
 * <p>The variables are {@code OSTREL_ENDPOINT}, {@code OSTREL_TOKEN_ENDPOINT}, {@code OSTREL_AUTH},
 * {@code OSTREL_CLIENT_ASSERTION_FILE}, {@code OSTREL_CLIENT_ID}, {@code OSTREL_CLIENT_SECRET},
 * {@code OSTREL_PRIVATE_KEY}, {@code OSTREL_PRIVATE_KEY_FILE}, {@code OSTREL_KEY_ID} and {@code
 * OSTREL_TLS_CA_FILE}.
 */
public final class Settings {
  static final String ENDPOINT = "OSTREL_ENDPOINT";
  static final String TOKEN_ENDPOINT = "OSTREL_TOKEN_ENDPOINT";
  static final String AUTH = "OSTREL_AUTH";
  static final String CLIENT_ASSERTION_FILE = "OSTREL_CLIENT_ASSERTION_FILE";
  static final String CLIENT_ID = "OSTREL_CLIENT_ID";
  static final String CLIENT_SECRET = "OSTREL_CLIENT_SECRET";
  static final String PRIVATE_KEY = "OSTREL_PRIVATE_KEY";
  static final String PRIVATE_KEY_FILE = "OSTREL_PRIVATE_KEY_FILE";
  static final String KEY_ID = "OSTREL_KEY_ID";
  static final String TLS_CA_FILE = "OSTREL_TLS_CA_FILE";

  /** Where a platform projects a federated client's assertion unless another file is named. */
  public static final String DEFAULT_CLIENT_ASSERTION_FILE = "/var/run/secrets/ostrel/token";

  private final Optional<Endpoint> endpoint;
  private final Optional<Endpoint> tokenEndpoint;
  private final Optional<AuthMethod> auth;
  private final Optional<Path> clientAssertionFile;
  private final Optional<ClientId> clientId;
  private final Optional<ClientSecret> clientSecret;
  private final Optional<PrivateKey> privateKey;
  private final Optional<Path> privateKeyFile;
  private final Optional<String> keyId;
  private final Optional<Path> certificateAuthority;
  private final Optional<Bounds> bounds;

  private Settings(Builder builder) {
    endpoint = Optional.ofNullable(builder.endpoint);
    tokenEndpoint = Optional.ofNullable(builder.tokenEndpoint);
    auth = Optional.ofNullable(builder.auth);
    clientAssertionFile = Optional.ofNullable(builder.clientAssertionFile);
    clientId = Optional.ofNullable(builder.clientId);
    clientSecret = Optional.ofNullable(builder.clientSecret);
    privateKey = Optional.ofNullable(builder.privateKey);
    privateKeyFile = Optional.ofNullable(builder.privateKeyFile);
    keyId = Optional.ofNullable(builder.keyId);
    certificateAuthority = Optional.ofNullable(builder.certificateAuthority);
    bounds = Optional.ofNullable(builder.bounds);
  }

  /**
   * Settings that give nothing in code until a setter says so.
   *
   * @return a builder
   */
  public static Builder builder() {
    return new Builder();
  }

  /**
   * The configuration these settings and {@code environment} describe together.
   *
   * @param environment where the settings not given in code are read from
   * @return the configuration
   */
  public Config resolve(Environment environment) {
    Endpoint gateway =
        endpoint.isPresent()
            ? endpoint.get()
            : endpointVariable(environment, ENDPOINT)
                .orElseThrow(() ->
                    new ConfigException(
                        ConfigException.Kind.ENDPOINT_REQUIRED,
                        "`" + ENDPOINT + "` is required and names the gateway a caller reaches"));
    Endpoint tokens =
        tokenEndpoint.isPresent()
            ? tokenEndpoint.get()
            : endpointVariable(environment, TOKEN_ENDPOINT).orElseGet(gateway::servingTokens);
    Optional<Path> authority =
        certificateAuthority.isPresent()
            ? certificateAuthority
            : environment.setting(TLS_CA_FILE).map(Path::of);
    return new Config(
        gateway, tokens, credentials(environment), authority, bounds.orElseGet(Bounds::defaults));
  }

  private Credentials credentials(Environment environment) {
    Path assertionFile =
        clientAssertionFile.orElseGet(() ->
            Path.of(
                environment.setting(CLIENT_ASSERTION_FILE).orElse(DEFAULT_CLIENT_ASSERTION_FILE)));
    Optional<AuthMethod> named =
        auth.isPresent() ? auth : environment.setting(AUTH).map(AuthMethod::parse);
    AuthMethod method;
    if (named.isPresent()) {
      method = named.get();
    } else if (environment.fileExists(assertionFile)) {
      method = AuthMethod.FEDERATION;
    } else {
      throw new ConfigException(
          ConfigException.Kind.NO_AUTH_METHOD,
          "no client authentication method: set `"
              + AUTH
              + "`, or project a client assertion into `"
              + assertionFile
              + "`");
    }
    Optional<ClientId> id = clientId.isPresent() ? clientId : clientIdVariable(environment);
    return switch (method) {
      case FEDERATION -> new Credentials.Federation(assertionFile, id);
      case CLIENT_SECRET ->
          new Credentials.ClientSecretCredentials(
              id.orElseThrow(Settings::clientIdRequired), clientSecret(environment));
      case PRIVATE_KEY_JWT ->
          new Credentials.PrivateKeyJwt(
              id.orElseThrow(Settings::clientIdRequired), privateKey(environment));
    };
  }

  private PrivateKey privateKey(Environment environment) {
    PrivateKey key;
    if (privateKey.isPresent()) {
      key = privateKey.get();
    } else if (privateKeyFile.isPresent()) {
      key = keyInFile(environment, privateKeyFile.get());
    } else {
      Optional<String> text = environment.setting(PRIVATE_KEY);
      Optional<String> file = environment.setting(PRIVATE_KEY_FILE);
      if (text.isPresent() && file.isPresent()) {
        throw new ConfigException(
            ConfigException.Kind.PRIVATE_KEY_TWICE,
            "`" + PRIVATE_KEY + "` and `" + PRIVATE_KEY_FILE + "` are both set; set one of them");
      }
      if (text.isPresent()) {
        key = parsedKey(text.get(), "`" + PRIVATE_KEY + "`");
      } else if (file.isPresent()) {
        key = keyInFile(environment, Path.of(file.get()));
      } else {
        throw new ConfigException(
            ConfigException.Kind.PRIVATE_KEY_MISSING,
            "`private_key_jwt` needs the client's private JWK, in `"
                + PRIVATE_KEY
                + "` or `"
                + PRIVATE_KEY_FILE
                + "`");
      }
    }
    Optional<String> id = keyId.isPresent() ? keyId : environment.setting(KEY_ID);
    return id.map(key::withKeyId).orElse(key);
  }

  private static PrivateKey keyInFile(Environment environment, Path path) {
    String text;
    try {
      text = environment.readFile(path);
    } catch (IOException unreadable) {
      throw new ConfigException(
          ConfigException.Kind.PRIVATE_KEY_FILE_UNREADABLE,
          "cannot read the private key from `"
              + path
              + "`: "
              + unreadable.getClass().getSimpleName());
    }
    return parsedKey(text, "`" + path + "`");
  }

  private static PrivateKey parsedKey(String text, String origin) {
    try {
      return PrivateKey.parse(text);
    } catch (PrivateKey.Unusable reason) {
      throw new ConfigException(
          ConfigException.Kind.PRIVATE_KEY_MALFORMED,
          "the private key in " + origin + " is unusable: " + reason.getMessage());
    }
  }

  private ClientSecret clientSecret(Environment environment) {
    if (clientSecret.isPresent()) {
      return clientSecret.get();
    }
    return environment
        .setting(CLIENT_SECRET)
        .map(ClientSecret::of)
        .orElseThrow(() ->
            new ConfigException(
                ConfigException.Kind.CLIENT_SECRET_REQUIRED,
                "`client_secret` needs the client's secret, in `" + CLIENT_SECRET + "`"));
  }

  private static ConfigException clientIdRequired() {
    return new ConfigException(
        ConfigException.Kind.CLIENT_ID_REQUIRED,
        "`client_secret` needs the id of the client it belongs to, in `" + CLIENT_ID + "`");
  }

  private static Optional<Endpoint> endpointVariable(Environment environment, String name) {
    Optional<String> value = environment.setting(name);
    if (value.isEmpty()) {
      return Optional.empty();
    }
    try {
      return Optional.of(Endpoint.parse(value.get()));
    } catch (ConfigException malformed) {
      throw new ConfigException(
          ConfigException.Kind.ENDPOINT_VARIABLE_MALFORMED,
          "`" + name + "` is no endpoint: " + malformed.getMessage());
    }
  }

  private static Optional<ClientId> clientIdVariable(Environment environment) {
    Optional<String> value = environment.setting(CLIENT_ID);
    if (value.isEmpty()) {
      return Optional.empty();
    }
    try {
      return Optional.of(ClientId.parse(value.get()));
    } catch (ConfigException malformed) {
      throw new ConfigException(
          ConfigException.Kind.CLIENT_ID_VARIABLE_MALFORMED,
          "`" + CLIENT_ID + "` is no client id: " + malformed.getMessage());
    }
  }

  /** Builds {@link Settings}. */
  public static final class Builder {
    private Endpoint endpoint;
    private Endpoint tokenEndpoint;
    private AuthMethod auth;
    private Path clientAssertionFile;
    private ClientId clientId;
    private ClientSecret clientSecret;
    private PrivateKey privateKey;
    private Path privateKeyFile;
    private String keyId;
    private Path certificateAuthority;
    private Bounds bounds;

    private Builder() {}

    /**
     * The gateway a caller reaches.
     *
     * @param endpoint the gateway
     * @return this builder
     */
    public Builder endpoint(Endpoint endpoint) {
      this.endpoint = endpoint;
      return this;
    }

    /**
     * The token endpoint, when it is not the one the gateway serves.
     *
     * @param tokenEndpoint the token endpoint
     * @return this builder
     */
    public Builder tokenEndpoint(Endpoint tokenEndpoint) {
      this.tokenEndpoint = tokenEndpoint;
      return this;
    }

    /**
     * The method the client authenticates with.
     *
     * @param auth the method
     * @return this builder
     */
    public Builder auth(AuthMethod auth) {
      this.auth = auth;
      return this;
    }

    /**
     * The file a federated client's assertion is projected into.
     *
     * @param clientAssertionFile the file
     * @return this builder
     */
    public Builder clientAssertionFile(Path clientAssertionFile) {
      this.clientAssertionFile = clientAssertionFile;
      return this;
    }

    /**
     * The client the caller authenticates as.
     *
     * @param clientId the client
     * @return this builder
     */
    public Builder clientId(ClientId clientId) {
      this.clientId = clientId;
      return this;
    }

    /**
     * The secret of a client that authenticates with one.
     *
     * @param clientSecret the secret
     * @return this builder
     */
    public Builder clientSecret(ClientSecret clientSecret) {
      this.clientSecret = clientSecret;
      return this;
    }

    /**
     * The private key of a {@code private_key_jwt} client.
     *
     * @param privateKey the key
     * @return this builder
     */
    public Builder privateKey(PrivateKey privateKey) {
      this.privateKey = privateKey;
      return this;
    }

    /**
     * The file holding the private JWK of a {@code private_key_jwt} client.
     *
     * @param privateKeyFile the file
     * @return this builder
     */
    public Builder privateKeyFile(Path privateKeyFile) {
      this.privateKeyFile = privateKeyFile;
      return this;
    }

    /**
     * The key id the assertions of a {@code private_key_jwt} client name.
     *
     * @param keyId the key id
     * @return this builder
     */
    public Builder keyId(String keyId) {
      this.keyId = keyId;
      return this;
    }

    /**
     * The file holding the certificate authority that signed the gateway's certificate.
     *
     * @param certificateAuthority the file
     * @return this builder
     */
    public Builder certificateAuthority(Path certificateAuthority) {
      this.certificateAuthority = certificateAuthority;
      return this;
    }

    /**
     * How long the client waits for a node and the largest message it takes from one.
     *
     * @param bounds the bounds
     * @return this builder
     */
    public Builder bounds(Bounds bounds) {
      this.bounds = bounds;
      return this;
    }

    /**
     * The settings given so far.
     *
     * @return the settings
     */
    public Settings build() {
      return new Settings(this);
    }
  }
}
