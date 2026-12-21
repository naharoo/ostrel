package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.sun.net.httpserver.HttpServer;
import java.io.IOException;
import java.io.InputStream;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.time.Duration;
import java.time.Instant;
import java.util.Optional;
import java.util.concurrent.atomic.AtomicReference;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

class TokenSourceTest {
  private static final Instant WALL = Instant.parse("2026-12-19T10:00:00Z");
  private static final Duration GRACE = Duration.ofSeconds(30);

  private static TokenForm grant() {
    return TokenForm.clientSecret(ClientId.parse("billing"), "s3cret");
  }

  private static Endpoint at(int port) {
    return Endpoint.parse("http://127.0.0.1:" + port + "/oauth2/token");
  }

  @Test
  void theRequestIsAFormPostAndTheAnswerIsItsStatusAndBody() throws Exception {
    AtomicReference<String> method = new AtomicReference<>();
    AtomicReference<String> contentType = new AtomicReference<>();
    AtomicReference<String> body = new AtomicReference<>();
    HttpServer server =
        HttpServer.create(new InetSocketAddress(InetAddress.getLoopbackAddress(), 0), 0);
    server.createContext(
        "/oauth2/token",
        exchange -> {
          method.set(exchange.getRequestMethod());
          contentType.set(exchange.getRequestHeaders().getFirst("Content-Type"));
          try (InputStream request = exchange.getRequestBody()) {
            body.set(new String(request.readAllBytes(), StandardCharsets.UTF_8));
          }
          byte[] answer =
              "{\"access_token\":\"t\",\"expires_in\":9}".getBytes(StandardCharsets.UTF_8);
          exchange.sendResponseHeaders(200, answer.length);
          exchange.getResponseBody().write(answer);
          exchange.close();
        });
    server.start();
    try {
      TokenSource source =
          TokenSource.over(
              at(server.getAddress().getPort()),
              Optional.empty(),
              ManualTime.startingAt(WALL).time());

      EndpointAnswer answer = source.ask(grant());

      assertEquals(200, answer.status());
      assertEquals(
          "{\"access_token\":\"t\",\"expires_in\":9}",
          new String(answer.body(), StandardCharsets.UTF_8));
      assertEquals("POST", method.get());
      assertEquals("application/x-www-form-urlencoded", contentType.get());
      assertEquals(grant().encoded(), body.get());
    } finally {
      server.stop(0);
    }
  }

  @Test
  void aRefusalIsAnAnswerForTheCallerToRead() throws Exception {
    HttpServer server =
        HttpServer.create(new InetSocketAddress(InetAddress.getLoopbackAddress(), 0), 0);
    server.createContext(
        "/oauth2/token",
        exchange -> {
          exchange.sendResponseHeaders(401, -1);
          exchange.close();
        });
    server.start();
    try {
      TokenSource source =
          TokenSource.over(
              at(server.getAddress().getPort()),
              Optional.empty(),
              ManualTime.startingAt(WALL).time());

      assertEquals(401, source.ask(grant()).status());
    } finally {
      server.stop(0);
    }
  }

  @Test
  void anEndpointThatCannotBeReachedIsTransient() {
    TokenSource source =
        TokenSource.over(
            Endpoint.parse("http://ostrel-test.invalid/oauth2/token"),
            Optional.empty(),
            ManualTime.startingAt(WALL).time());

    TokenException refused = assertThrows(TokenException.class, () -> source.ask(grant()));

    assertEquals(TokenException.Kind.ENDPOINT_UNREACHABLE, refused.kind());
    assertTrue(refused.isTransient());
    assertTrue(
        refused.getMessage().startsWith("the token endpoint cannot be reached: "),
        refused.getMessage());
  }

  @Test
  void anEndpointThatNeverAnswersIsGivenUpOnWhenTheRequestBoundPasses() throws Exception {
    ManualTime clock = ManualTime.startingAt(WALL);
    try (ServerSocket silent = new ServerSocket(0, 1, InetAddress.getLoopbackAddress())) {
      TokenSource source =
          TokenSource.over(at(silent.getLocalPort()), Optional.empty(), clock.time());
      AtomicReference<Throwable> thrown = new AtomicReference<>();
      Thread asking =
          Thread.ofVirtual()
              .start(() -> {
                try {
                  source.ask(grant());
                } catch (TokenException failure) {
                  thrown.set(failure);
                }
              });

      clock.awaitAsleep(TokenSource.REQUEST, 1);
      clock.advance(TokenSource.REQUEST_BOUND.minusNanos(1));
      assertEquals(1, clock.asleep(TokenSource.REQUEST));
      clock.advance(Duration.ofNanos(1));
      asking.join(GRACE);

      assertEquals(Duration.ofSeconds(10), TokenSource.REQUEST_BOUND);
      assertEquals("sdk-token-request", TokenSource.REQUEST.name());
      TokenException refused = (TokenException) thrown.get();
      assertEquals(
          "the token endpoint cannot be reached: the request was not answered in time",
          refused.getMessage());
      assertTrue(refused.isTransient());
    }
  }

  @Test
  void anAuthorityFileThatCannotBeReadMakesTheEndpointUnreachable(@TempDir Path directory) {
    TokenSource source =
        TokenSource.over(
            Endpoint.parse("https://127.0.0.1:1/oauth2/token"),
            Optional.of(directory.resolve("missing.pem")),
            ManualTime.startingAt(WALL).time());

    TokenException refused = assertThrows(TokenException.class, () -> source.ask(grant()));

    assertEquals(TokenException.Kind.ENDPOINT_UNREACHABLE, refused.kind());
    assertTrue(
        refused
            .getMessage()
            .startsWith(
                "the token endpoint cannot be reached: cannot read the certificate authority"));
  }

  @Test
  void anAuthorityFileThatHoldsNoCertificateMakesTheEndpointUnreachable(@TempDir Path directory)
      throws IOException {
    Path pem = Files.writeString(directory.resolve("ca.pem"), "not a certificate");
    TokenSource source =
        TokenSource.over(
            Endpoint.parse("https://127.0.0.1:1/oauth2/token"),
            Optional.of(pem),
            ManualTime.startingAt(WALL).time());

    TokenException refused = assertThrows(TokenException.class, () -> source.ask(grant()));

    assertEquals(
        "the token endpoint cannot be reached: the certificate authority in `"
            + pem
            + "` holds no certificate",
        refused.getMessage());
  }

  @Test
  void theFileReaderReadsTheBytesOfAFile(@TempDir Path directory) throws IOException {
    Path file = Files.writeString(directory.resolve("token"), "abc");
    TokenSource source =
        TokenSource.over(at(1), Optional.empty(), ManualTime.startingAt(WALL).time());

    assertEquals("abc", new String(source.readFile(file), StandardCharsets.UTF_8));
  }
}
