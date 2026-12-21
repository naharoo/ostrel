package io.github.naharoo.ostrel.sdk;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.util.Optional;
import java.util.concurrent.atomic.AtomicInteger;

/** The tokens of a client that a token endpoint issues in turn: {@code tok-1}, {@code tok-2}... */
final class NumberedTokens implements TokenSource {
  private final AtomicInteger issued = new AtomicInteger();
  private volatile TokenException failure;

  static ClientTokens over(NumberedTokens source, ManualTime clock) {
    return new ClientTokens(
        new Credentials.Federation(Path.of("/var/run/secrets/ostrel/token"), Optional.empty()),
        source,
        clock.time());
  }

  int issued() {
    return issued.get();
  }

  void failWith(TokenException failure) {
    this.failure = failure;
  }

  @Override
  public byte[] readFile(Path path) throws IOException {
    return "assertion".getBytes(StandardCharsets.UTF_8);
  }

  @Override
  public EndpointAnswer ask(TokenForm form) throws TokenException {
    if (failure != null) {
      throw failure;
    }
    String body =
        "{\"access_token\":\"tok-"
            + issued.incrementAndGet()
            + "\",\"token_type\":\"Bearer\",\"expires_in\":3600}";
    return new EndpointAnswer(200, body.getBytes(StandardCharsets.UTF_8));
  }
}
