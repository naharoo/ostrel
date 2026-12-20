package io.github.naharoo.ostrel.sdk;

import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.time.Duration;
import java.util.List;
import java.util.Map;
import java.util.Optional;

/**
 * The access tokens of one client: fetched before the first RPC and renewed once two thirds of a
 * token's lifetime have passed, measured on the monotonic clock so that a wall clock that steps
 * cannot move it.
 */
final class ClientTokens {
  private static final List<Integer> REFUSALS = List.of(400, 401);
  private static final int ISSUED = 200;

  private record Held(AccessToken token, Moment renewAt) {}

  private final Credentials credentials;
  private final TokenSource source;
  private final Time time;
  private final Optional<Endpoint> tokenEndpoint;
  private Held held;

  ClientTokens(Credentials credentials, TokenSource source, Time time) {
    this(credentials, source, time, Optional.empty());
  }

  private ClientTokens(
      Credentials credentials, TokenSource source, Time time, Optional<Endpoint> tokenEndpoint) {
    this.credentials = credentials;
    this.source = source;
    this.time = time;
    this.tokenEndpoint = tokenEndpoint;
  }

  /**
   * The tokens of a client that signs its own assertions, which name the token endpoint they are
   * for.
   */
  ClientTokens withTokenEndpoint(Endpoint endpoint) {
    return new ClientTokens(credentials, source, time, Optional.of(endpoint));
  }

  /**
   * The token the next RPC carries: the held one until its renewal point, a freshly fetched one
   * after that. Two callers that race on a renewal both fetch, which costs one grant and keeps the
   * lock off the fetch.
   */
  AccessToken token() throws TokenException {
    Held current = held();
    if (current != null && time.now().compareTo(current.renewAt) < 0) {
      return current.token;
    }
    Issued issued = issued(source.ask(grant()));
    Held fresh =
        new Held(issued.token, time.now().plus(issued.lifetime.dividedBy(3).multipliedBy(2)));
    synchronized (this) {
      held = fresh;
    }
    return issued.token;
  }

  /**
   * Drops the held token, so the next ask fetches one. The gateway answering {@code
   * UNAUTHENTICATED} is the one reason to renew a token still considered fresh.
   */
  synchronized void renew() {
    held = null;
  }

  private synchronized Held held() {
    return held;
  }

  private TokenForm grant() throws TokenException {
    return switch (credentials) {
      case Credentials.Federation federation ->
          TokenForm.federated(assertion(federation.assertionFile()), federation.clientId());
      case Credentials.ClientSecretCredentials secret ->
          TokenForm.clientSecret(secret.clientId(), secret.secret().expose());
      case Credentials.PrivateKeyJwt signing -> {
        Endpoint audience = tokenEndpoint.orElseThrow(TokenException::noAudience);
        yield TokenForm.privateKeyJwt(
            signing.key().assertion(signing.clientId(), audience, time.wall()), signing.clientId());
      }
    };
  }

  /**
   * A federated client's assertion is read at every grant, because the platform projecting it
   * replaces the file before it expires.
   */
  private String assertion(Path path) throws TokenException {
    byte[] contents;
    try {
      contents = source.readFile(path);
    } catch (IOException unreadable) {
      throw TokenException.assertionUnreadable(path, unreadable.getClass().getSimpleName());
    }
    String text;
    try {
      text =
          StandardCharsets.UTF_8
              .newDecoder()
              .onMalformedInput(CodingErrorAction.REPORT)
              .onUnmappableCharacter(CodingErrorAction.REPORT)
              .decode(ByteBuffer.wrap(contents))
              .toString();
    } catch (CharacterCodingException notText) {
      throw TokenException.assertionNotText(path);
    }
    if (text.isBlank()) {
      throw TokenException.assertionEmpty(path);
    }
    return text.strip();
  }

  private record Issued(AccessToken token, Duration lifetime) {}

  private static Issued issued(EndpointAnswer answer) throws TokenException {
    if (REFUSALS.contains(answer.status())) {
      Optional<TokenException> refusal = refusal(answer.body());
      if (refusal.isPresent()) {
        throw refusal.get();
      }
      throw TokenException.unexpectedStatus(answer.status());
    }
    if (answer.status() != ISSUED) {
      throw TokenException.unexpectedStatus(answer.status());
    }
    Map<String, Object> body = body(answer.body());
    Object token = body.get("access_token");
    if (token == null) {
      throw TokenException.malformed(
          TokenException.Kind.MALFORMED_NO_ACCESS_TOKEN, "it names no access token");
    }
    if (!(token instanceof String text)) {
      throw unreadable();
    }
    if (text.isEmpty()) {
      throw TokenException.malformed(
          TokenException.Kind.MALFORMED_EMPTY_ACCESS_TOKEN, "its access token is empty");
    }
    Object lifetime = body.get("expires_in");
    if (lifetime == null) {
      throw TokenException.malformed(
          TokenException.Kind.MALFORMED_NO_LIFETIME,
          "it says nothing about how long its token lives, so the sdk cannot renew it");
    }
    if (!(lifetime instanceof Long seconds) || seconds < 0) {
      throw unreadable();
    }
    if (seconds == 0) {
      throw TokenException.malformed(
          TokenException.Kind.MALFORMED_ZERO_LIFETIME, "its access token lives for no time at all");
    }
    return new Issued(new AccessToken(text), Duration.ofSeconds(seconds));
  }

  private static Map<String, Object> body(byte[] bytes) throws TokenException {
    try {
      return Json.parseObject(new String(bytes, StandardCharsets.UTF_8));
    } catch (JsonException notJson) {
      throw unreadable();
    }
  }

  private static TokenException unreadable() {
    return TokenException.malformed(
        TokenException.Kind.MALFORMED_UNREADABLE, "it cannot be read as one");
  }

  private static Optional<TokenException> refusal(byte[] bytes) {
    try {
      Map<String, Object> body = Json.parseObject(new String(bytes, StandardCharsets.UTF_8));
      if (!(body.get("error") instanceof String error)) {
        return Optional.empty();
      }
      String detail =
          body.get("error_description") instanceof String description && !description.isEmpty()
              ? error + ": " + description
              : error;
      return Optional.of(TokenException.refused(detail));
    } catch (JsonException notJson) {
      return Optional.empty();
    }
  }
}
