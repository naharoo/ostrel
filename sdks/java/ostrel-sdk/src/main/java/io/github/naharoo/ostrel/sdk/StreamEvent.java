package io.github.naharoo.ostrel.sdk;

/** What a stream delivers: a frame, and then, for good, how it ended. */
sealed interface StreamEvent<T> {
  /** One frame the peer wrote. */
  record Frame<T>(T frame) implements StreamEvent<T> {}

  /** The end of the stream, which every later read answers again. */
  record End<T>(RpcStatus status) implements StreamEvent<T> {}
}
