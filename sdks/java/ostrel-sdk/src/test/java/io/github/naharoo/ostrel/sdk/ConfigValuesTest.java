package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.time.Duration;
import org.junit.jupiter.api.Test;

class ConfigValuesTest {
  @Test
  void anHttpEndpointIsPlaintext() {
    Endpoint endpoint = Endpoint.parse("http://ostrel.ostrel.svc:7700");

    assertEquals("http://ostrel.ostrel.svc:7700/", endpoint.text());
    assertFalse(endpoint.isTls());
    assertEquals("ostrel.ostrel.svc", endpoint.host());
    assertEquals(7700, endpoint.port());
  }

  @Test
  void anHttpsEndpointIsTlsAndDefaultsItsPort() {
    Endpoint endpoint = Endpoint.parse("https://ostrel.example");

    assertTrue(endpoint.isTls());
    assertEquals(443, endpoint.port());
  }

  @Test
  void anHttpEndpointDefaultsItsPortTo80() {
    assertEquals(80, Endpoint.parse("http://ostrel.example").port());
  }

  @Test
  void theTokenEndpointIsServedUnderTheOAuthPath() {
    assertEquals(
        "http://ostrel.example:7700/oauth2/token",
        Endpoint.parse("http://ostrel.example:7700").servingTokens().text());
    assertEquals(
        "http://ostrel.example:7700/oauth2/token",
        Endpoint.parse("http://ostrel.example:7700/").servingTokens().text());
  }

  @Test
  void anEmptyEndpointIsRefused() {
    ConfigException refused = assertThrows(ConfigException.class, () -> Endpoint.parse(""));

    assertEquals(ConfigException.Kind.ENDPOINT_EMPTY, refused.kind());
    assertEquals("an endpoint is empty", refused.getMessage());
  }

  @Test
  void anEndpointWithoutASchemeIsRefused() {
    ConfigException refused =
        assertThrows(ConfigException.class, () -> Endpoint.parse("ostrel.example:7700"));

    assertEquals(ConfigException.Kind.ENDPOINT_SCHEME_MISSING, refused.kind());
    assertEquals("an endpoint must name the scheme `http` or `https`", refused.getMessage());
  }

  @Test
  void anEndpointOfAnotherSchemeIsRefused() {
    ConfigException refused =
        assertThrows(ConfigException.class, () -> Endpoint.parse("ftp://ostrel.example"));

    assertEquals(ConfigException.Kind.ENDPOINT_SCHEME_UNKNOWN, refused.kind());
    assertEquals("`ftp` is no endpoint scheme; use `http` or `https`", refused.getMessage());
  }

  @Test
  void anEndpointWithoutAHostIsRefused() {
    ConfigException refused = assertThrows(ConfigException.class, () -> Endpoint.parse("http://"));

    assertEquals(ConfigException.Kind.ENDPOINT_MALFORMED, refused.kind());
    assertEquals("an endpoint is no uri", refused.getMessage());
  }

  @Test
  void anEndpointWhoseHostIsMissingButWhosePortIsGivenIsRefused() {
    ConfigException refused =
        assertThrows(ConfigException.class, () -> Endpoint.parse("http://:7700"));

    assertEquals(ConfigException.Kind.ENDPOINT_HOST_MISSING, refused.kind());
    assertEquals("an endpoint must name a host", refused.getMessage());
  }

  @Test
  void aClientIdKeepsItsText() {
    assertEquals(
        "system:serviceaccount:payments:billing",
        ClientId.parse("system:serviceaccount:payments:billing").value());
  }

  @Test
  void anEmptyClientIdIsRefused() {
    ConfigException refused = assertThrows(ConfigException.class, () -> ClientId.parse(""));

    assertEquals(ConfigException.Kind.CLIENT_ID_EMPTY, refused.kind());
    assertEquals("a client id is empty", refused.getMessage());
  }

  @Test
  void aClientIdWithWhitespaceIsRefused() {
    ConfigException refused = assertThrows(ConfigException.class, () -> ClientId.parse("a b"));

    assertEquals(ConfigException.Kind.CLIENT_ID_WHITESPACE, refused.kind());
    assertEquals("a client id contains whitespace", refused.getMessage());
  }

  @Test
  void aClientSecretIsNeverPrinted() {
    ClientSecret secret = ClientSecret.of("hunter2");

    assertEquals("hunter2", secret.expose());
    assertEquals("ClientSecret(<redacted>)", secret.toString());
  }

  @Test
  void anEmptyClientSecretIsRefused() {
    ConfigException refused = assertThrows(ConfigException.class, () -> ClientSecret.of(""));

    assertEquals(ConfigException.Kind.CLIENT_SECRET_EMPTY, refused.kind());
    assertEquals("a client secret is empty", refused.getMessage());
  }

  @Test
  void everyAuthMethodIsParsedByItsName() {
    assertEquals(AuthMethod.FEDERATION, AuthMethod.parse("federation"));
    assertEquals(AuthMethod.CLIENT_SECRET, AuthMethod.parse("client_secret"));
    assertEquals(AuthMethod.PRIVATE_KEY_JWT, AuthMethod.parse("private_key_jwt"));
  }

  @Test
  void anUnknownAuthMethodNamesAllThreeThatExist() {
    ConfigException refused = assertThrows(ConfigException.class, () -> AuthMethod.parse("basic"));

    assertEquals(ConfigException.Kind.UNKNOWN_AUTH_METHOD, refused.kind());
    assertEquals(
        "`OSTREL_AUTH` is `basic`, which is no client authentication method; use `federation`, `client_secret` or `private_key_jwt`",
        refused.getMessage());
  }

  @Test
  void theDefaultBoundsAreTheOnesTheProtocolHasAlwaysUsed() {
    Bounds bounds = Bounds.defaults();

    assertEquals(Duration.ofSeconds(10), bounds.connect());
    assertEquals(Duration.ofSeconds(10), bounds.attempt());
    assertEquals(Duration.ofSeconds(2), bounds.sessionOpenStart());
    assertEquals(Duration.ofSeconds(10), bounds.sessionOpenCap());
    assertEquals(32 * 1024 * 1024, bounds.maxDecodingMessageBytes());
  }

  @Test
  void aZeroConnectBoundIsRefused() {
    ConfigException refused =
        assertThrows(ConfigException.class, () -> Bounds.defaults().withConnect(Duration.ZERO));

    assertEquals(ConfigException.Kind.BOUND_NOTHING, refused.kind());
    assertEquals(
        "the connect bound is nothing: a client would give up before it began",
        refused.getMessage());
  }

  @Test
  void aZeroAttemptBoundIsRefused() {
    ConfigException refused =
        assertThrows(ConfigException.class, () -> Bounds.defaults().withAttempt(Duration.ZERO));

    assertEquals(
        "the attempt bound is nothing: a client would give up before it began",
        refused.getMessage());
  }

  @Test
  void aZeroDecodingLimitIsRefused() {
    ConfigException refused =
        assertThrows(ConfigException.class, () -> Bounds.defaults().withMaxDecodingMessageBytes(0));

    assertEquals(
        "the decoding limit bound is nothing: a client would give up before it began",
        refused.getMessage());
  }

  @Test
  void aZeroSessionOpenBoundIsRefused() {
    ConfigException refused =
        assertThrows(
            ConfigException.class,
            () -> Bounds.defaults().withSessionOpen(Duration.ZERO, Duration.ofSeconds(10)));

    assertEquals(
        "the session opening start bound is nothing: a client would give up before it began",
        refused.getMessage());
  }

  @Test
  void aSessionOpenStartAboveItsCapIsRefused() {
    ConfigException refused =
        assertThrows(
            ConfigException.class,
            () ->
                Bounds.defaults().withSessionOpen(Duration.ofSeconds(11), Duration.ofSeconds(10)));

    assertEquals(ConfigException.Kind.BOUND_OPENING_ABOVE_CAP, refused.kind());
    assertEquals(
        "the first attempt to open a Session may wait PT11S, longer than the PT10S no attempt waits more than",
        refused.getMessage());
  }

  @Test
  void aSessionOpenStartEqualToItsCapIsAccepted() {
    Bounds bounds =
        Bounds.defaults().withSessionOpen(Duration.ofSeconds(10), Duration.ofSeconds(10));

    assertEquals(Duration.ofSeconds(10), bounds.sessionOpenStart());
  }
}
