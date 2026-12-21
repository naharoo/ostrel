package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.ByteString;

/** How a handler ended, in the terms the wire speaks: bytes, since the runtime holds no codec. */
sealed interface Handled {
  /**
   * The encoded response of the op.
   *
   * @param payload the response
   */
  record Response(ByteString payload) implements Handled {}

  /**
   * An error the op declares.
   *
   * @param typeName the protobuf type of the error
   * @param payload the encoded error
   * @param retryable whether the handler vouches that it committed nothing
   * @param message a human-readable message the node sanitizes, empty when none
   */
  record Declared(String typeName, ByteString payload, boolean retryable, String message)
      implements Handled {}

  /**
   * An error the op does not declare, such as a request that does not decode. The description is
   * for the responder's own log: the node is told only that the handler failed with an error the op
   * does not declare.
   *
   * @param description what went wrong
   */
  record Undeclared(String description) implements Handled {}

  /** The handler stopped because its call was cancelled, which the node is told as it is. */
  record Stopped() implements Handled {}
}
