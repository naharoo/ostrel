package io.github.naharoo.ostrel.sdk;

import java.util.HashMap;
import java.util.Map;
import java.util.Optional;
import java.util.Set;
import java.util.TreeSet;
import java.util.stream.Collectors;

/**
 * The arguments each command of the vocabulary lists, and the refusal of any other.
 *
 * <p>A driver that ignores an argument it does not know plays a scenario written for a primitive it
 * has never implemented, and answers it ok. The table is what {@code vocabulary.md} and {@code
 * PROTOCOL.md} list, and a test reads those documents against it.
 */
final class ConformanceVocabulary {
  private static final Set<String> ENVELOPE = Set.of("id", "cmd", "trace");

  private static final Set<String> CALL =
      Set.of(
          "op",
          "payload",
          "opening",
          "first_item",
          "timeout_ms",
          "key",
          "dedup",
          "user_token",
          "target_group",
          "metadata",
          "request_type");

  private static final Map<String, Set<String>> TABLE = table();

  private ConformanceVocabulary() {}

  private static Map<String, Set<String>> table() {
    Map<String, Set<String>> rows = new HashMap<>();
    rows.put("connect", Set.of("assertion", "client_id"));
    rows.put("advance", Set.of("ms"));
    rows.put("asleep", Set.of("wait", "count", "began"));
    rows.put("waits", Set.of());
    rows.put("jitter", Set.of("draw"));
    rows.put("call", CALL);
    rows.put("start", callAnd("handle"));
    rows.put("start_broadcast", callAnd("handle"));
    rows.put("attach", Set.of("call_id", "handle", "timeout_ms", "expecting"));
    rows.put("result", Set.of("handle", "progress"));
    rows.put("cancel", Set.of("handle", "reason"));
    for (String name : new String[] {"detach", "next_branch", "collect_broadcast"}) {
      rows.put(name, Set.of("handle"));
    }
    rows.put("cancel_call", Set.of("call_id", "reason"));
    rows.put("cancel_by_key", Set.of("op", "key", "reason"));
    rows.put("status", Set.of("call_id", "with_result"));
    rows.put("attach_broadcast", Set.of("call_id", "handle"));
    rows.put("open_stream", callAnd("pattern", "stream"));
    rows.put("send_item", Set.of("stream", "item"));
    for (String name :
        new String[] {"close_sender", "drop_sender", "next_item", "stream_response"}) {
      rows.put(name, Set.of("stream"));
    }
    rows.put("cancel_stream", Set.of("stream", "reason"));
    rows.put(
        "serve", Set.of("as", "ops", "group", "capacity", "drain_timeout_ms", "labels", "and"));
    for (String name : new String[] {"ready", "shutdown", "served"}) {
      rows.put(name, Set.of("serve"));
    }
    rows.put("release", Set.of("gate"));
    rows.put("reports", Set.of("count"));
    rows.put("warned", Set.of());
    return Map.copyOf(rows);
  }

  private static Set<String> callAnd(String... more) {
    Set<String> all = new TreeSet<>(CALL);
    all.addAll(Set.of(more));
    return Set.copyOf(all);
  }

  /** The arguments of a command that lists them, or empty for a command the table does not name. */
  static Optional<Set<String>> argumentsOf(String command) {
    return Optional.ofNullable(TABLE.get(command));
  }

  /**
   * Why the command is refused, or empty when every argument of it is one the command lists. A
   * command the table does not name is left alone: the dispatcher answers it unknown_command, and
   * that answer must not be pre-empted by one about its arguments.
   */
  static Optional<String> unknownArgument(String command, Map<String, Object> arguments) {
    Set<String> listed = TABLE.get(command);
    if (listed == null) {
      return Optional.empty();
    }
    Set<String> unknown = new TreeSet<>();
    for (String argument : arguments.keySet()) {
      if (!listed.contains(argument) && !ENVELOPE.contains(argument)) {
        unknown.add(argument);
      }
    }
    if (unknown.isEmpty()) {
      return Optional.empty();
    }
    String named = unknown.stream().map(name -> "`" + name + "`").collect(Collectors.joining(", "));
    return Optional.of(named + " is not an argument of `" + command + "`");
  }
}
