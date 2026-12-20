package io.github.naharoo.ostrel.sdk;

import java.io.IOException;
import java.io.InputStream;
import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import java.security.cert.Certificate;
import java.security.cert.CertificateFactory;
import java.time.Duration;
import java.util.Collection;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutionException;
import javax.net.ssl.SSLContext;
import javax.net.ssl.TrustManagerFactory;

/**
 * Where a client's access tokens come from: the file its assertion is projected into, and the token
 * endpoint.
 */
interface TokenSource {
  /** The wait that bounds one request to the token endpoint. */
  Wait REQUEST = Wait.named("sdk-token-request");

  /** How long the token endpoint has to answer one request. */
  Duration REQUEST_BOUND = Duration.ofSeconds(10);

  byte[] readFile(Path path) throws IOException;

  /** Posts one client credentials grant to the token endpoint. */
  EndpointAnswer ask(TokenForm form) throws TokenException;

  /**
   * The source of a client that reads files from disk and posts to {@code endpoint}, trusting
   * {@code authority} if given.
   */
  static TokenSource over(Endpoint endpoint, Optional<Path> authority, Time time) {
    return new TokenSource() {
      @Override
      public byte[] readFile(Path path) throws IOException {
        return Files.readAllBytes(path);
      }

      @Override
      public EndpointAnswer ask(TokenForm form) throws TokenException {
        HttpClient.Builder client = HttpClient.newBuilder();
        if (authority.isPresent()) {
          client.sslContext(trusting(authority.get()));
        }
        HttpRequest request =
            HttpRequest.newBuilder(URI.create(endpoint.text()))
                .header("Content-Type", "application/x-www-form-urlencoded")
                .POST(HttpRequest.BodyPublishers.ofString(form.encoded(), StandardCharsets.UTF_8))
                .build();
        CompletableFuture<HttpResponse<byte[]>> sent =
            client.build().sendAsync(request, HttpResponse.BodyHandlers.ofByteArray());
        try {
          HttpResponse<byte[]> answer = time.within(REQUEST, REQUEST_BOUND, sent);
          return new EndpointAnswer(answer.statusCode(), answer.body());
        } catch (Time.Elapsed elapsed) {
          sent.cancel(true);
          throw TokenException.endpointUnreachable("the request was not answered in time");
        } catch (ExecutionException failed) {
          Throwable cause = failed.getCause();
          throw TokenException.endpointUnreachable(
              cause.getClass().getSimpleName()
                  + (cause.getMessage() == null ? "" : ": " + cause.getMessage()));
        }
      }
    };
  }

  private static SSLContext trusting(Path authority) throws TokenException {
    byte[] pem;
    try {
      pem = Files.readAllBytes(authority);
    } catch (IOException unreadable) {
      throw TokenException.endpointUnreachable(
          "cannot read the certificate authority from `"
              + authority
              + "`: "
              + unreadable.getClass().getSimpleName());
    }
    try (InputStream stream = new java.io.ByteArrayInputStream(pem)) {
      Collection<? extends Certificate> certificates =
          CertificateFactory.getInstance("X.509").generateCertificates(stream);
      if (certificates.isEmpty()) {
        throw holdsNone(authority);
      }
      KeyStore roots = KeyStore.getInstance(KeyStore.getDefaultType());
      roots.load(null, null);
      int index = 0;
      for (Certificate certificate : certificates) {
        roots.setCertificateEntry("authority-" + index++, certificate);
      }
      TrustManagerFactory trust =
          TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm());
      trust.init(roots);
      SSLContext context = SSLContext.getInstance("TLS");
      context.init(null, trust.getTrustManagers(), null);
      return context;
    } catch (IOException | GeneralSecurityException notAuthority) {
      throw holdsNone(authority);
    }
  }

  private static TokenException holdsNone(Path authority) {
    return TokenException.endpointUnreachable(
        "the certificate authority in `" + authority + "` holds no certificate");
  }
}
