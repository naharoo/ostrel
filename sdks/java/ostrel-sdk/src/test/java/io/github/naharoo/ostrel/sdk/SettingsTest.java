package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.io.IOException;
import java.nio.file.Path;
import java.util.HashMap;
import java.util.Map;
import java.util.Optional;
import java.util.Set;
import org.junit.jupiter.api.Test;

class SettingsTest {
  private static final String ED25519_JWK =
      "{\"kty\":\"OKP\",\"crv\":\"Ed25519\",\"x\":\"11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo\",\"d\":\"nWGxne_9WmC6hEr0kuwsxERJxWl7MmkZcDusAxyuf2A\"}";

  /** The environment of a process: variables, and files that exist with their text. */
  private static final class Fake implements Environment {
    final Map<String, String> variables = new HashMap<>();
    final Map<Path, String> files = new HashMap<>();
    final Set<Path> existing = new java.util.HashSet<>();

    Fake with(String name, String value) {
      variables.put(name, value);
      return this;
    }

    Fake file(String path, String text) {
      files.put(Path.of(path), text);
      existing.add(Path.of(path));
      return this;
    }

    @Override
    public Optional<String> variable(String name) {
      return Optional.ofNullable(variables.get(name));
    }

    @Override
    public boolean fileExists(Path path) {
      return existing.contains(path);
    }

    @Override
    public String readFile(Path path) throws IOException {
      String text = files.get(path);
      if (text == null) {
        throw new java.nio.file.NoSuchFileException(path.toString());
      }
      return text;
    }
  }

  private static Fake withEndpoint() {
    return new Fake().with("OSTREL_ENDPOINT", "http://ostrel.example:7700");
  }

  private static ConfigException refusedBy(Fake environment) {
    return assertThrows(
        ConfigException.class, () -> Settings.builder().build().resolve(environment));
  }

  @Test
  void theEndpointIsRequired() {
    ConfigException refused = refusedBy(new Fake());

    assertEquals(ConfigException.Kind.ENDPOINT_REQUIRED, refused.kind());
    assertEquals(
        "`OSTREL_ENDPOINT` is required and names the gateway a caller reaches",
        refused.getMessage());
  }

  @Test
  void anEndpointVariableSetToNothingIsAMistake() {
    ConfigException refused = refusedBy(new Fake().with("OSTREL_ENDPOINT", ""));

    assertEquals(ConfigException.Kind.VARIABLE_EMPTY, refused.kind());
    assertEquals("`OSTREL_ENDPOINT` is set to nothing", refused.getMessage());
  }

  @Test
  void anEndpointVariableThatIsNoEndpointNamesTheVariableAndTheReason() {
    ConfigException refused = refusedBy(new Fake().with("OSTREL_ENDPOINT", "ftp://x"));

    assertEquals(ConfigException.Kind.ENDPOINT_VARIABLE_MALFORMED, refused.kind());
    assertEquals(
        "`OSTREL_ENDPOINT` is no endpoint: `ftp` is no endpoint scheme; use `http` or `https`",
        refused.getMessage());
  }

  @Test
  void theTokenEndpointDefaultsToTheOneTheGatewayServes() {
    Config config =
        Settings.builder()
            .build()
            .resolve(
                withEndpoint()
                    .with("OSTREL_AUTH", "client_secret")
                    .with("OSTREL_CLIENT_ID", "billing")
                    .with("OSTREL_CLIENT_SECRET", "s"));

    assertEquals("http://ostrel.example:7700/oauth2/token", config.tokenEndpoint().text());
  }

  @Test
  void theTokenEndpointVariableNamesAnotherOne() {
    Config config =
        Settings.builder()
            .build()
            .resolve(
                withEndpoint()
                    .with("OSTREL_TOKEN_ENDPOINT", "https://idp.example/token")
                    .with("OSTREL_AUTH", "client_secret")
                    .with("OSTREL_CLIENT_ID", "billing")
                    .with("OSTREL_CLIENT_SECRET", "s"));

    assertEquals("https://idp.example/token", config.tokenEndpoint().text());
  }

  @Test
  void aSettingGivenInCodeWinsOverItsVariable() {
    Config config =
        Settings.builder()
            .endpoint(Endpoint.parse("http://code.example:1"))
            .auth(AuthMethod.CLIENT_SECRET)
            .clientId(ClientId.parse("code-client"))
            .clientSecret(ClientSecret.of("code-secret"))
            .build()
            .resolve(
                withEndpoint()
                    .with("OSTREL_AUTH", "federation")
                    .with("OSTREL_CLIENT_ID", "env-client")
                    .with("OSTREL_CLIENT_SECRET", "env-secret"));

    assertEquals("http://code.example:1/", config.endpoint().text());
    assertEquals(
        new Credentials.ClientSecretCredentials(
            ClientId.parse("code-client"), ClientSecret.of("code-secret")),
        config.credentials());
  }

  @Test
  void aProjectedAssertionFileSelectsFederationWhenNoMethodIsNamed() {
    Config config =
        Settings.builder()
            .build()
            .resolve(withEndpoint().file("/var/run/secrets/ostrel/token", "jwt"));

    assertEquals(
        new Credentials.Federation(Path.of("/var/run/secrets/ostrel/token"), Optional.empty()),
        config.credentials());
  }

  @Test
  void theAssertionFileVariableNamesAnotherFileAndTheClientIdIsOptionalForFederation() {
    Config config =
        Settings.builder()
            .build()
            .resolve(
                withEndpoint()
                    .with("OSTREL_CLIENT_ASSERTION_FILE", "/tokens/mine")
                    .with("OSTREL_CLIENT_ID", "billing")
                    .file("/tokens/mine", "jwt"));

    assertEquals(
        new Credentials.Federation(Path.of("/tokens/mine"), Optional.of(ClientId.parse("billing"))),
        config.credentials());
  }

  @Test
  void aNamedFederationNeedsNoProjectedFileYet() {
    Config config =
        Settings.builder().build().resolve(withEndpoint().with("OSTREL_AUTH", "federation"));

    assertEquals(
        new Credentials.Federation(Path.of("/var/run/secrets/ostrel/token"), Optional.empty()),
        config.credentials());
  }

  @Test
  void noMethodAndNoProjectedFileIsRefusedNamingTheFile() {
    ConfigException refused = refusedBy(withEndpoint());

    assertEquals(ConfigException.Kind.NO_AUTH_METHOD, refused.kind());
    assertEquals(
        "no client authentication method: set `OSTREL_AUTH`, or project a client assertion into `/var/run/secrets/ostrel/token`",
        refused.getMessage());
  }

  @Test
  void anAuthVariableOfAnUnknownMethodIsRefused() {
    ConfigException refused = refusedBy(withEndpoint().with("OSTREL_AUTH", "basic"));

    assertEquals(ConfigException.Kind.UNKNOWN_AUTH_METHOD, refused.kind());
  }

  @Test
  void clientSecretNeedsTheClientId() {
    ConfigException refused =
        refusedBy(
            withEndpoint().with("OSTREL_AUTH", "client_secret").with("OSTREL_CLIENT_SECRET", "s"));

    assertEquals(ConfigException.Kind.CLIENT_ID_REQUIRED, refused.kind());
    assertEquals(
        "`client_secret` needs the id of the client it belongs to, in `OSTREL_CLIENT_ID`",
        refused.getMessage());
  }

  @Test
  void clientSecretNeedsTheSecret() {
    ConfigException refused =
        refusedBy(
            withEndpoint()
                .with("OSTREL_AUTH", "client_secret")
                .with("OSTREL_CLIENT_ID", "billing"));

    assertEquals(ConfigException.Kind.CLIENT_SECRET_REQUIRED, refused.kind());
    assertEquals(
        "`client_secret` needs the client's secret, in `OSTREL_CLIENT_SECRET`",
        refused.getMessage());
  }

  @Test
  void aClientIdVariableThatIsNoClientIdNamesTheVariable() {
    ConfigException refused =
        refusedBy(withEndpoint().with("OSTREL_AUTH", "federation").with("OSTREL_CLIENT_ID", "a b"));

    assertEquals(ConfigException.Kind.CLIENT_ID_VARIABLE_MALFORMED, refused.kind());
    assertEquals(
        "`OSTREL_CLIENT_ID` is no client id: a client id contains whitespace",
        refused.getMessage());
  }

  @Test
  void privateKeyJwtTakesItsKeyFromTheVariable() {
    Config config =
        Settings.builder()
            .build()
            .resolve(
                withEndpoint()
                    .with("OSTREL_AUTH", "private_key_jwt")
                    .with("OSTREL_CLIENT_ID", "billing")
                    .with("OSTREL_PRIVATE_KEY", ED25519_JWK)
                    .with("OSTREL_KEY_ID", "k1"));

    Credentials.PrivateKeyJwt credentials = (Credentials.PrivateKeyJwt) config.credentials();
    assertEquals(ClientId.parse("billing"), credentials.clientId());
    assertEquals(PrivateKey.fromJwk(ED25519_JWK).withKeyId("k1"), credentials.key());
  }

  @Test
  void privateKeyJwtTakesItsKeyFromAFile() {
    Config config =
        Settings.builder()
            .build()
            .resolve(
                withEndpoint()
                    .with("OSTREL_AUTH", "private_key_jwt")
                    .with("OSTREL_CLIENT_ID", "billing")
                    .with("OSTREL_PRIVATE_KEY_FILE", "/keys/jwk")
                    .file("/keys/jwk", ED25519_JWK));

    assertEquals(
        PrivateKey.fromJwk(ED25519_JWK), ((Credentials.PrivateKeyJwt) config.credentials()).key());
  }

  @Test
  void privateKeyJwtWithBothTheVariableAndTheFileIsRefused() {
    ConfigException refused =
        refusedBy(
            withEndpoint()
                .with("OSTREL_AUTH", "private_key_jwt")
                .with("OSTREL_CLIENT_ID", "billing")
                .with("OSTREL_PRIVATE_KEY", ED25519_JWK)
                .with("OSTREL_PRIVATE_KEY_FILE", "/keys/jwk"));

    assertEquals(ConfigException.Kind.PRIVATE_KEY_TWICE, refused.kind());
    assertEquals(
        "`OSTREL_PRIVATE_KEY` and `OSTREL_PRIVATE_KEY_FILE` are both set; set one of them",
        refused.getMessage());
  }

  @Test
  void privateKeyJwtWithNoKeyIsRefused() {
    ConfigException refused =
        refusedBy(
            withEndpoint()
                .with("OSTREL_AUTH", "private_key_jwt")
                .with("OSTREL_CLIENT_ID", "billing"));

    assertEquals(ConfigException.Kind.PRIVATE_KEY_MISSING, refused.kind());
    assertEquals(
        "`private_key_jwt` needs the client's private JWK, in `OSTREL_PRIVATE_KEY` or `OSTREL_PRIVATE_KEY_FILE`",
        refused.getMessage());
  }

  @Test
  void privateKeyJwtNeedsTheClientId() {
    ConfigException refused =
        refusedBy(
            withEndpoint()
                .with("OSTREL_AUTH", "private_key_jwt")
                .with("OSTREL_PRIVATE_KEY", ED25519_JWK));

    assertEquals(ConfigException.Kind.CLIENT_ID_REQUIRED, refused.kind());
  }

  @Test
  void aKeyFileThatCannotBeReadIsRefusedNamingItAndTheReason() {
    ConfigException refused =
        refusedBy(
            withEndpoint()
                .with("OSTREL_AUTH", "private_key_jwt")
                .with("OSTREL_CLIENT_ID", "billing")
                .with("OSTREL_PRIVATE_KEY_FILE", "/keys/gone"));

    assertEquals(ConfigException.Kind.PRIVATE_KEY_FILE_UNREADABLE, refused.kind());
    assertEquals(
        "cannot read the private key from `/keys/gone`: NoSuchFileException", refused.getMessage());
  }

  @Test
  void aKeyFileThatHoldsNoKeyNamesTheFileAndNeverQuotesIt() {
    ConfigException refused =
        refusedBy(
            withEndpoint()
                .with("OSTREL_AUTH", "private_key_jwt")
                .with("OSTREL_CLIENT_ID", "billing")
                .with("OSTREL_PRIVATE_KEY_FILE", "/keys/bad")
                .file("/keys/bad", "not json at all"));

    assertEquals(ConfigException.Kind.PRIVATE_KEY_MALFORMED, refused.kind());
    assertEquals(
        "the private key in `/keys/bad` is unusable: it is no JSON object", refused.getMessage());
  }

  @Test
  void aKeyVariableThatHoldsNoKeyNamesTheVariable() {
    ConfigException refused =
        refusedBy(
            withEndpoint()
                .with("OSTREL_AUTH", "private_key_jwt")
                .with("OSTREL_CLIENT_ID", "billing")
                .with("OSTREL_PRIVATE_KEY", "{}"));

    assertEquals(
        "the private key in `OSTREL_PRIVATE_KEY` is unusable: it has no `kty`",
        refused.getMessage());
  }

  @Test
  void theCertificateAuthorityIsTakenFromItsVariable() {
    Config config =
        Settings.builder()
            .build()
            .resolve(
                withEndpoint()
                    .with("OSTREL_AUTH", "federation")
                    .with("OSTREL_TLS_CA_FILE", "/tls/ca.pem"));

    assertEquals(Optional.of(Path.of("/tls/ca.pem")), config.certificateAuthority());
  }

  @Test
  void noCertificateAuthorityMeansTheSystemRoots() {
    Config config =
        Settings.builder().build().resolve(withEndpoint().with("OSTREL_AUTH", "federation"));

    assertEquals(Optional.empty(), config.certificateAuthority());
    assertEquals(Bounds.defaults(), config.bounds());
  }

  @Test
  void aRelativeAssertionFilePathIsKeptAsGiven() {
    Config config =
        Settings.builder()
            .clientAssertionFile(Path.of("relative/token"))
            .build()
            .resolve(withEndpoint().file("relative/token", "jwt"));

    assertTrue(config.credentials() instanceof Credentials.Federation);
    assertEquals(
        Path.of("relative/token"), ((Credentials.Federation) config.credentials()).assertionFile());
  }
}
