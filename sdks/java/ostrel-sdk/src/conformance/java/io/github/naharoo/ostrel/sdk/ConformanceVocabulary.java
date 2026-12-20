package io.github.naharoo.ostrel.sdk;

import java.util.Map;
import java.util.Optional;
import java.util.Set;

/** The arguments each command of the vocabulary lists, and the refusal of any other. */
final class ConformanceVocabulary {
  private ConformanceVocabulary() {}

  /** The arguments of a command that lists them, or empty for a command the table does not name. */
  static Optional<Set<String>> argumentsOf(String command) {
    return Optional.empty();
  }

  /** Why the command is refused, or empty when every argument of it is one the command lists. */
  static Optional<String> unknownArgument(String command, Map<String, Object> arguments) {
    return Optional.empty();
  }
}
