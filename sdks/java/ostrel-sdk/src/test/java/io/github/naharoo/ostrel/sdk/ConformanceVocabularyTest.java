package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.Set;
import java.util.TreeMap;
import java.util.TreeSet;
import org.junit.jupiter.api.Test;

class ConformanceVocabularyTest {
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

  @Test
  void anArgumentACommandDoesNotListIsRefusedByNameWithTheCommand() {
    assertEquals(
        Optional.of("`mss` is not an argument of `advance`"),
        ConformanceVocabulary.unknownArgument("advance", Map.of("ms", 1, "mss", 2)));
  }

  @Test
  void severalUnknownArgumentsAreNamedSortedAndEachInBackticks() {
    assertEquals(
        Optional.of("`alpha`, `zeta` is not an argument of `advance`"),
        ConformanceVocabulary.unknownArgument("advance", Map.of("ms", 1, "zeta", 1, "alpha", 2)));
  }

  @Test
  void aMisspelledBeganOfAsleepIsRefusedAndArmedIsNotAnArgumentOfIt() {
    assertEquals(
        Optional.of("`begun` is not an argument of `asleep`"),
        ConformanceVocabulary.unknownArgument("asleep", Map.of("wait", "w", "begun", 2)));
    assertEquals(
        Optional.of("`armed` is not an argument of `asleep`"),
        ConformanceVocabulary.unknownArgument("asleep", Map.of("wait", "w", "armed", 1)));
  }

  @Test
  void everyListedArgumentAndTheEnvelopePass() {
    assertEquals(
        Optional.empty(),
        ConformanceVocabulary.unknownArgument("asleep", Map.of("wait", "w", "count", 1)));
    assertEquals(
        Optional.empty(),
        ConformanceVocabulary.unknownArgument("asleep", Map.of("wait", "w", "began", 2)));
    assertEquals(Optional.empty(), ConformanceVocabulary.unknownArgument("waits", Map.of()));
    assertEquals(
        Optional.empty(),
        ConformanceVocabulary.unknownArgument(
            "advance", Map.of("id", "1", "cmd", "advance", "ms", 1, "trace", Map.of())));
  }

  @Test
  void aCommandTheTableDoesNotNameIsLeftToBeAnsweredUnknownCommand() {
    assertEquals(
        Optional.empty(),
        ConformanceVocabulary.unknownArgument("no_such_command", Map.of("anything", 1)));
    assertEquals(Optional.empty(), ConformanceVocabulary.argumentsOf("no_such_command"));
  }

  @Test
  void aCommandThatStartsACallTakesTheArgumentsOfACallAndItsOwn() {
    assertEquals(
        Optional.empty(),
        ConformanceVocabulary.unknownArgument("start", Map.of("op", "a.v1.S/M", "handle", "h")));
    assertEquals(
        Optional.empty(),
        ConformanceVocabulary.unknownArgument(
            "open_stream", Map.of("op", "a.v1.S/M", "pattern", "p", "stream", "s")));
    assertEquals(
        Optional.of("`handle` is not an argument of `call`"),
        ConformanceVocabulary.unknownArgument("call", Map.of("op", "a.v1.S/M", "handle", "h")));
  }

  @Test
  void theTableListsForEveryCommandTheArgumentsTheDocumentsList() throws IOException {
    Set<String> seen = new TreeSet<>();
    for (String file : List.of("vocabulary.md", "PROTOCOL.md")) {
      for (Map.Entry<String, Set<String>> row : documented(file).entrySet()) {
        Optional<Set<String>> listed = ConformanceVocabulary.argumentsOf(row.getKey());
        if (listed.isEmpty()) {
          continue;
        }
        seen.add(row.getKey());
        assertEquals(
            row.getValue(),
            new TreeSet<>(listed.get()),
            "the arguments of `" + row.getKey() + "` in " + file);
      }
    }
    assertTrue(seen.size() >= 30, "only " + seen.size() + " commands of the documents were found");
  }

  @Test
  void everyCommandTheDriverDispatchesIsInTheTable() throws IOException {
    Set<String> documented = new TreeSet<>();
    for (String file : List.of("vocabulary.md", "PROTOCOL.md")) {
      documented.addAll(documented(file).keySet());
    }
    for (String command : documented) {
      assertTrue(
          ConformanceVocabulary.argumentsOf(command).isPresent(),
          "`" + command + "` is documented and has no row in the table");
    }
  }

  private static Map<String, Set<String>> documented(String file) throws IOException {
    Path directory = Path.of("").toAbsolutePath();
    while (!Files.isDirectory(directory.resolve("sdks/conformance"))) {
      directory = directory.getParent();
    }
    Map<String, Set<String>> rows = new TreeMap<>();
    boolean inCommandTable = false;
    for (String line : Files.readAllLines(directory.resolve("sdks/conformance").resolve(file))) {
      String[] cells = line.split("\\|", -1);
      for (int index = 0; index < cells.length; index++) {
        cells[index] = cells[index].trim();
      }
      if (cells.length > 2 && cells[1].equals("Command") && cells[2].equals("Arguments")) {
        inCommandTable = true;
        continue;
      }
      if (!line.startsWith("|")) {
        inCommandTable = false;
      }
      if (!inCommandTable || cells.length < 4) {
        continue;
      }
      String first = cells[1];
      if (!first.startsWith("`") || !first.endsWith("`") || first.length() < 3) {
        continue;
      }
      String command = first.substring(1, first.length() - 1);
      if (!command.matches("[a-z_]+")) {
        continue;
      }
      Set<String> names = new TreeSet<>();
      String[] pieces = cells[2].split("`", -1);
      for (int index = 1; index < pieces.length; index += 2) {
        String name = pieces[index].replaceAll("\\?+$", "");
        if (name.matches("[a-z_]+")) {
          names.add(name);
        }
      }
      if (cells[2].startsWith("a call")) {
        names.addAll(CALL);
      }
      rows.put(command, names);
    }
    return rows;
  }
}
