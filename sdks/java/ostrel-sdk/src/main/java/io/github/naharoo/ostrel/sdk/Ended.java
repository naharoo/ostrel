package io.github.naharoo.ostrel.sdk;

import java.time.Duration;

/** How a Session ended, which decides what the responder does next. */
sealed interface Ended {
  /** The responder shut down in order, and the node knows. */
  record Drained() implements Ended {}

  /** The node asks the responder to continue elsewhere. */
  record GoAway(Duration after) implements Ended {}

  /** The Session stopped carrying frames. */
  record Broken(Break reason) implements Ended {}

  /** What no other node would answer differently. */
  record Failed(ServeException error) implements Ended {}
}
