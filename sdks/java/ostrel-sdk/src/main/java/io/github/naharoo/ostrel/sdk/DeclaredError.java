package io.github.naharoo.ostrel.sdk;

/** An error an op declares, as the responder reported it. */
final class DeclaredError {
  private final String typeName;
  private final byte[] payload;
  private final boolean retryable;
  private final String message;
  private final Executed executed;

  /**
   * An error the responder reported.
   *
   * @param typeName the fully-qualified protobuf type of the error
   * @param payload the encoded error
   * @param retryable whether the responder marked the error worth another attempt
   * @param message the message the responder gave the error, after the node sanitized it
   * @param executed whether the op's handler ran, as the outcome of the call said
   */
  DeclaredError(
      String typeName, byte[] payload, boolean retryable, String message, Executed executed) {
    this.typeName = typeName;
    this.payload = payload.clone();
    this.retryable = retryable;
    this.message = message;
    this.executed = executed;
  }

  String typeName() {
    return typeName;
  }

  byte[] payload() {
    return payload.clone();
  }

  boolean retryable() {
    return retryable;
  }

  String message() {
    return message;
  }

  Executed executed() {
    return executed;
  }
}
