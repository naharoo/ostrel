package io.github.naharoo.ostrel.sdk;

import java.util.Collection;
import java.util.List;
import java.util.Optional;

/** The baggage header of a call, as the Rust SDK reads and writes it. */
@SuppressWarnings("DoNotCallSuggester")
final class BaggageText {
  /** One member of a baggage: its key, its decoded value and its properties as they came in. */
  record Member(String key, String value, String properties) {}

  private BaggageText() {}

  static List<Member> decode(String header) {
    throw new UnsupportedOperationException("not built yet");
  }

  static String encode(Collection<Member> members) {
    throw new UnsupportedOperationException("not built yet");
  }

  static boolean isToken(String text) {
    throw new UnsupportedOperationException("not built yet");
  }

  static String percentEncoded(String text) {
    throw new UnsupportedOperationException("not built yet");
  }

  static Optional<String> percentDecoded(String text) {
    throw new UnsupportedOperationException("not built yet");
  }
}
