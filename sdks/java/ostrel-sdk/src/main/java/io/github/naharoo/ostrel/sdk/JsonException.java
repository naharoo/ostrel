package io.github.naharoo.ostrel.sdk;

/** Text that is no JSON the runtime reads. */
final class JsonException extends RuntimeException {
  private static final long serialVersionUID = 1L;

  JsonException(String message) {
    super(message);
  }
}
