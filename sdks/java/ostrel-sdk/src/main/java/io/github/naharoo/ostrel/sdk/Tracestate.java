package io.github.naharoo.ostrel.sdk;

/** The trace state of a call, as the Rust SDK reads and writes it. */
@SuppressWarnings("DoNotCallSuggester")
final class Tracestate {
  private Tracestate() {}

  /**
   * The header of the trace state a text holds: its members in the order they came in, or nothing
   * when the text has none or fails to read.
   */
  static String normalized(String text) {
    throw new UnsupportedOperationException("not built yet");
  }
}
