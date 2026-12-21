package io.github.naharoo.ostrel.sdk;

/** What the token endpoint answered one grant with. */
final class EndpointAnswer {
  private final int status;
  private final byte[] body;

  EndpointAnswer(int status, byte[] body) {
    this.status = status;
    this.body = body.clone();
  }

  int status() {
    return status;
  }

  byte[] body() {
    return body.clone();
  }
}
