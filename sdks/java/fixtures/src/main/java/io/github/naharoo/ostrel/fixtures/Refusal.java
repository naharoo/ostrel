package io.github.naharoo.ostrel.fixtures;

import io.github.naharoo.ostrel.sdk.CallException;
import io.github.naharoo.ostrel.sdk.ServeException;

/**
 * The message a node gave when it refused, read out of what the Java SDK reports, so that the
 * languages of the matrix print the same line for the same refusal. A refused call carries the
 * node's message as the detail of its outcome, and a refused Session as the node message of its
 * {@link ServeException}; nothing reads prose.
 */
final class Refusal {
  /** What a fixture says of a call that did not complete. */
  static String ofCall(Throwable failed) {
    if (failed instanceof CallException call && !call.detail().isEmpty()) {
      return call.detail();
    }
    return String.valueOf(failed.getMessage());
  }

  /** What a fixture says of a responder that never became ready. */
  static String ofServing(Throwable failed) {
    if (failed instanceof ServeException serve
        && serve.nodeMessage().filter(message -> !message.isEmpty()).isPresent()) {
      return serve.nodeMessage().orElseThrow();
    }
    return String.valueOf(failed.getMessage());
  }

  private Refusal() {}
}
