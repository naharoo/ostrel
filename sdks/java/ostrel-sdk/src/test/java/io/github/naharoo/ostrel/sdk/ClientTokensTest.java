package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.NoSuchFileException;
import java.nio.file.Path;
import java.time.Duration;
import java.time.Instant;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Base64;
import java.util.Deque;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import org.junit.jupiter.api.Test;

class ClientTokensTest {
  private static final Instant WALL = Instant.parse("2026-12-19T10:00:00Z");
  private static final Path FILE = Path.of("/var/run/secrets/ostrel/token");
  private static final ClientId BILLING = ClientId.parse("billing");
  private static final Endpoint TOKEN_ENDPOINT =
      Endpoint.parse("https://ostrel.example/oauth2/token");
  private static final String ED25519_JWK =
      "{\"kty\":\"OKP\",\"crv\":\"Ed25519\",\"x\":\"11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo\",\"d\":\"nWGxne_9WmC6hEr0kuwsxERJxWl7MmkZcDusAxyuf2A\"}";

  /** A token source that answers from a script and remembers what it was asked. */
  private static final class Scripted implements TokenSource {
    final List<TokenForm> asked = new ArrayList<>();
    final Deque<Object> answers = new ArrayDeque<>();
    byte[] fileContents = "projected-assertion\n".getBytes(StandardCharsets.UTF_8);
    IOException unreadable;

    Scripted answering(int status, String body) {
      answers.add(new EndpointAnswer(status, body.getBytes(StandardCharsets.UTF_8)));
      return this;
    }

    Scripted failing(TokenException failure) {
      answers.add(failure);
      return this;
    }

    @Override
    public byte[] readFile(Path path) throws IOException {
      assertEquals(FILE, path);
      if (unreadable != null) {
        throw unreadable;
      }
      return fileContents;
    }

    @Override
    public EndpointAnswer ask(TokenForm form) throws TokenException {
      asked.add(form);
      Object next = answers.remove();
      if (next instanceof TokenException failure) {
        throw failure;
      }
      return (EndpointAnswer) next;
    }
  }

  private static String issued(String token, long expiresIn) {
    return "{\"access_token\":\""
        + token
        + "\",\"token_type\":\"Bearer\",\"expires_in\":"
        + expiresIn
        + "}";
  }

  private static ClientTokens federated(Scripted source, ManualTime clock) {
    return new ClientTokens(
        new Credentials.Federation(FILE, Optional.empty()), source, clock.time());
  }

  private static Map<String, String> fields(TokenForm form) {
    Map<String, String> fields = new java.util.LinkedHashMap<>();
    form.fields().forEach(field -> fields.put(field.getKey(), field.getValue()));
    return fields;
  }

  private static TokenException refusedBy(ClientTokens tokens) {
    return assertThrows(TokenException.class, tokens::token);
  }

  @Test
  void aFederatedClientPresentsTheTrimmedAssertionTheFileHoldsNow() throws Exception {
    Scripted source = new Scripted().answering(200, issued("t1", 300));
    ClientTokens tokens = federated(source, ManualTime.startingAt(WALL));

    assertEquals("t1", tokens.token().expose());

    assertEquals(
        Map.of(
            "grant_type",
            "client_credentials",
            "client_assertion_type",
            "urn:ietf:params:oauth:client-assertion-type:jwt-bearer",
            "client_assertion",
            "projected-assertion"),
        fields(source.asked.get(0)));
    assertEquals(
        List.of("grant_type", "client_assertion_type", "client_assertion"),
        source.asked.get(0).fields().stream().map(Map.Entry::getKey).toList());
  }

  @Test
  void aFederatedClientThatNamesItselfSendsItsClientIdLast() throws Exception {
    Scripted source = new Scripted().answering(200, issued("t1", 300));
    ClientTokens tokens =
        new ClientTokens(
            new Credentials.Federation(FILE, Optional.of(BILLING)),
            source,
            ManualTime.startingAt(WALL).time());

    tokens.token();

    assertEquals(
        List.of("grant_type", "client_assertion_type", "client_assertion", "client_id"),
        source.asked.get(0).fields().stream().map(Map.Entry::getKey).toList());
    assertEquals("billing", fields(source.asked.get(0)).get("client_id"));
  }

  @Test
  void aClientSecretGrantCarriesTheIdAndTheSecret() throws Exception {
    Scripted source = new Scripted().answering(200, issued("t1", 300));
    ClientTokens tokens =
        new ClientTokens(
            new Credentials.ClientSecretCredentials(BILLING, ClientSecret.of("s3cret")),
            source,
            ManualTime.startingAt(WALL).time());

    tokens.token();

    assertEquals(
        List.of(
            Map.entry("grant_type", "client_credentials"),
            Map.entry("client_id", "billing"),
            Map.entry("client_secret", "s3cret")),
        source.asked.get(0).fields());
  }

  @Test
  void aPrivateKeyJwtGrantSignsAnAssertionForTheTokenEndpointAtTheWallTime() throws Exception {
    Scripted source = new Scripted().answering(200, issued("t1", 300));
    ClientTokens tokens =
        new ClientTokens(
                new Credentials.PrivateKeyJwt(BILLING, PrivateKey.fromJwk(ED25519_JWK)),
                source,
                ManualTime.startingAt(WALL).time())
            .withTokenEndpoint(TOKEN_ENDPOINT);

    tokens.token();

    Map<String, String> grant = fields(source.asked.get(0));
    assertEquals("billing", grant.get("client_id"));
    assertEquals(
        List.of("grant_type", "client_assertion_type", "client_assertion", "client_id"),
        source.asked.get(0).fields().stream().map(Map.Entry::getKey).toList());
    String claims =
        new String(
            Base64.getUrlDecoder().decode(grant.get("client_assertion").split("\\.", -1)[1]),
            StandardCharsets.UTF_8);
    Map<String, Object> decoded = Json.parseObject(claims);
    assertEquals("https://ostrel.example/oauth2/token", decoded.get("aud"));
    assertEquals(WALL.plusSeconds(60).getEpochSecond(), decoded.get("exp"));
  }

  @Test
  void aPrivateKeyJwtClientToldNoTokenEndpointHasNoAudienceToSignFor() {
    ClientTokens tokens =
        new ClientTokens(
            new Credentials.PrivateKeyJwt(BILLING, PrivateKey.fromJwk(ED25519_JWK)),
            new Scripted(),
            ManualTime.startingAt(WALL).time());

    TokenException refused = refusedBy(tokens);

    assertEquals(TokenException.Kind.NO_AUDIENCE, refused.kind());
    assertEquals(
        "the client signs its assertions for a token endpoint, and was told none",
        refused.getMessage());
    assertFalse(refused.isTransient());
  }

  @Test
  void aTokenIsHeldUntilTwoThirdsOfItsLifetimeHavePassed() throws Exception {
    ManualTime clock = ManualTime.startingAt(WALL);
    Scripted source =
        new Scripted().answering(200, issued("t1", 300)).answering(200, issued("t2", 300));
    ClientTokens tokens = federated(source, clock);

    assertEquals("t1", tokens.token().expose());
    clock.advance(Duration.ofSeconds(199));
    assertEquals("t1", tokens.token().expose());
    assertEquals(1, source.asked.size());
    clock.advance(Duration.ofSeconds(1));
    assertEquals("t2", tokens.token().expose());
    assertEquals(2, source.asked.size());
  }

  @Test
  void aLifetimeThatDoesNotDivideByThreeRenewsAtAThirdTruncatedToTheNanosecondTimesTwo()
      throws Exception {
    ManualTime clock = ManualTime.startingAt(WALL);
    Scripted source =
        new Scripted().answering(200, issued("t1", 10)).answering(200, issued("t2", 10));
    ClientTokens tokens = federated(source, clock);

    tokens.token();
    clock.advance(Duration.ofSeconds(6).plusNanos(666_666_665));
    assertEquals("t1", tokens.token().expose());
    clock.advance(Duration.ofNanos(1));
    assertEquals("t2", tokens.token().expose());
  }

  @Test
  void aRenewedTokenIsMeasuredFromTheMomentItWasFetched() throws Exception {
    ManualTime clock = ManualTime.startingAt(WALL);
    Scripted source =
        new Scripted()
            .answering(200, issued("t1", 30))
            .answering(200, issued("t2", 30))
            .answering(200, issued("t3", 30));
    ClientTokens tokens = federated(source, clock);

    tokens.token();
    clock.advance(Duration.ofSeconds(20));
    tokens.token();
    clock.advance(Duration.ofSeconds(19));
    assertEquals("t2", tokens.token().expose());
    clock.advance(Duration.ofSeconds(1));
    assertEquals("t3", tokens.token().expose());
  }

  @Test
  void renewingDropsTheHeldTokenSoTheNextAskFetchesOne() throws Exception {
    Scripted source =
        new Scripted().answering(200, issued("t1", 300)).answering(200, issued("t2", 300));
    ClientTokens tokens = federated(source, ManualTime.startingAt(WALL));

    tokens.token();
    tokens.renew();

    assertEquals("t2", tokens.token().expose());
  }

  @Test
  void aFailedFetchHoldsNothingSoTheNextAskFetchesAgain() throws Exception {
    Scripted source =
        new Scripted()
            .failing(TokenException.endpointUnreachable("connection reset"))
            .answering(200, issued("t1", 300));
    ClientTokens tokens = federated(source, ManualTime.startingAt(WALL));

    TokenException first = refusedBy(tokens);

    assertTrue(first.isTransient());
    assertEquals("the token endpoint cannot be reached: connection reset", first.getMessage());
    assertEquals("t1", tokens.token().expose());
  }

  @Test
  void aFileThatCannotBeReadIsRefusedNamingItAndTheReason() {
    Scripted source = new Scripted();
    source.unreadable = new NoSuchFileException(FILE.toString());

    TokenException refused = refusedBy(federated(source, ManualTime.startingAt(WALL)));

    assertEquals(TokenException.Kind.ASSERTION_UNREADABLE, refused.kind());
    assertEquals(
        "cannot read the client assertion from `/var/run/secrets/ostrel/token`: NoSuchFileException",
        refused.getMessage());
    assertFalse(refused.isTransient());
    assertTrue(source.asked.isEmpty());
  }

  @Test
  void aFileThatIsNoTextIsRefused() {
    Scripted source = new Scripted();
    source.fileContents = new byte[] {(byte) 0xff, (byte) 0xfe};

    TokenException refused = refusedBy(federated(source, ManualTime.startingAt(WALL)));

    assertEquals(TokenException.Kind.ASSERTION_NOT_TEXT, refused.kind());
    assertEquals(
        "the client assertion in `/var/run/secrets/ostrel/token` is not text",
        refused.getMessage());
  }

  @Test
  void aFileThatHoldsOnlyWhitespaceIsRefused() {
    Scripted source = new Scripted();
    source.fileContents = " \n\t".getBytes(StandardCharsets.UTF_8);

    TokenException refused = refusedBy(federated(source, ManualTime.startingAt(WALL)));

    assertEquals(TokenException.Kind.ASSERTION_EMPTY, refused.kind());
    assertEquals(
        "the client assertion in `/var/run/secrets/ostrel/token` is empty", refused.getMessage());
  }

  @Test
  void aRefusedGrantReportsTheErrorAndItsDescription() {
    Scripted source =
        new Scripted()
            .answering(
                401, "{\"error\":\"invalid_client\",\"error_description\":\"unknown client\"}");

    TokenException refused = refusedBy(federated(source, ManualTime.startingAt(WALL)));

    assertEquals(TokenException.Kind.REFUSED, refused.kind());
    assertEquals(
        "the token endpoint refused the client's credentials: invalid_client: unknown client",
        refused.getMessage());
    assertFalse(refused.isTransient());
  }

  @Test
  void aRefusalWithoutADescriptionReportsTheErrorAlone() {
    Scripted source =
        new Scripted().answering(400, "{\"error\":\"invalid_request\",\"error_description\":\"\"}");

    assertEquals(
        "the token endpoint refused the client's credentials: invalid_request",
        refusedBy(federated(source, ManualTime.startingAt(WALL))).getMessage());
  }

  @Test
  void aRefusalThatIsNoErrorResponseIsAnUnexpectedStatus() {
    Scripted source = new Scripted().answering(401, "<html>nope</html>");

    TokenException refused = refusedBy(federated(source, ManualTime.startingAt(WALL)));

    assertEquals(TokenException.Kind.UNEXPECTED_STATUS, refused.kind());
    assertEquals(
        "the token endpoint answered 401, which is no token response", refused.getMessage());
    assertFalse(refused.isTransient());
  }

  @Test
  void aServerErrorIsTransientAndAnyOtherUnexpectedStatusIsNot() {
    for (int status : new int[] {500, 503, 599}) {
      TokenException refused =
          refusedBy(federated(new Scripted().answering(status, ""), ManualTime.startingAt(WALL)));
      assertTrue(refused.isTransient(), "status " + status);
    }
    for (int status : new int[] {201, 204, 302, 403, 404, 429}) {
      TokenException refused =
          refusedBy(federated(new Scripted().answering(status, ""), ManualTime.startingAt(WALL)));
      assertFalse(refused.isTransient(), "status " + status);
      assertEquals(
          "the token endpoint answered " + status + ", which is no token response",
          refused.getMessage());
    }
  }

  private static void assertMalformed(String body, TokenException.Kind kind, String reason) {
    TokenException refused =
        refusedBy(federated(new Scripted().answering(200, body), ManualTime.startingAt(WALL)));

    assertEquals(kind, refused.kind(), body);
    assertEquals(
        "the token endpoint's answer is no token response: " + reason, refused.getMessage(), body);
    assertFalse(refused.isTransient());
  }

  @Test
  void anAnswerThatIsNoTokenResponseIsRefusedForTheReasonItFails() {
    assertMalformed(
        "not json", TokenException.Kind.MALFORMED_UNREADABLE, "it cannot be read as one");
    assertMalformed("[1]", TokenException.Kind.MALFORMED_UNREADABLE, "it cannot be read as one");
    assertMalformed(
        "{\"access_token\":7,\"expires_in\":3}",
        TokenException.Kind.MALFORMED_UNREADABLE,
        "it cannot be read as one");
    assertMalformed(
        "{\"access_token\":\"t\",\"expires_in\":-3}",
        TokenException.Kind.MALFORMED_UNREADABLE,
        "it cannot be read as one");
    assertMalformed(
        "{\"access_token\":\"t\",\"expires_in\":1.5}",
        TokenException.Kind.MALFORMED_UNREADABLE,
        "it cannot be read as one");
    assertMalformed(
        "{\"expires_in\":3}",
        TokenException.Kind.MALFORMED_NO_ACCESS_TOKEN,
        "it names no access token");
    assertMalformed(
        "{\"access_token\":null,\"expires_in\":3}",
        TokenException.Kind.MALFORMED_NO_ACCESS_TOKEN,
        "it names no access token");
    assertMalformed(
        "{\"access_token\":\"\",\"expires_in\":3}",
        TokenException.Kind.MALFORMED_EMPTY_ACCESS_TOKEN,
        "its access token is empty");
    assertMalformed(
        "{\"access_token\":\"t\"}",
        TokenException.Kind.MALFORMED_NO_LIFETIME,
        "it says nothing about how long its token lives, so the sdk cannot renew it");
    assertMalformed(
        "{\"access_token\":\"t\",\"expires_in\":null}",
        TokenException.Kind.MALFORMED_NO_LIFETIME,
        "it says nothing about how long its token lives, so the sdk cannot renew it");
    assertMalformed(
        "{\"access_token\":\"t\",\"expires_in\":0}",
        TokenException.Kind.MALFORMED_ZERO_LIFETIME,
        "its access token lives for no time at all");
  }

  @Test
  void aTokenIsNeverPrintedAndAGrantPrintsOnlyItsFieldNames() throws Exception {
    Scripted source = new Scripted().answering(200, issued("very-secret-token", 300));

    AccessToken token = federated(source, ManualTime.startingAt(WALL)).token();

    assertEquals("AccessToken(<redacted>)", token.toString());
    assertEquals(
        "TokenForm[grant_type, client_assertion_type, client_assertion]",
        source.asked.get(0).toString());
  }

  @Test
  void aFormIsEncodedAsTheEndpointReadsIt() {
    TokenForm form = TokenForm.clientSecret(BILLING, "a b&c=d/é");

    assertEquals(
        "grant_type=client_credentials&client_id=billing&client_secret=a+b%26c%3Dd%2F%C3%A9",
        form.encoded());
  }
}
