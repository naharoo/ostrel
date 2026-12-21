package io.github.naharoo.ostrel.sdk;

import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;

/**
 * The trace state of a call, as the Rust SDK reads and writes it: the first 32 pieces of a text
 * split on commas, each trimmed of spaces and tabs and read as a key and a value, with any failure
 * leaving no trace state at all. It is held as the header it writes back, because the trace state
 * of OpenTelemetry for Java would drop the duplicate keys and the values this rule accepts.
 */
final class Tracestate {
  private static final int MAX_PIECES = 32;
  private static final int MAX_BYTES = 256;
  private static final int VENDOR_BYTES = 13;

  private Tracestate() {}

  /**
   * The header of the trace state a text holds: its members in the order they came in, or nothing
   * when the text has none or fails to read.
   */
  static String normalized(String text) {
    StringBuilder header = new StringBuilder();
    List<String> pieces = pieces(text);
    for (String raw : pieces.subList(0, Math.min(MAX_PIECES, pieces.size()))) {
      String piece = trimmed(raw);
      if (piece.isEmpty()) {
        continue;
      }
      int equals = piece.indexOf('=');
      if (equals < 0) {
        return "";
      }
      String key = piece.substring(0, equals);
      String value = withoutLeadingEquals(piece.substring(equals));
      if (!validKey(key) || !validValue(value)) {
        return "";
      }
      if (header.length() > 0) {
        header.append(',');
      }
      header.append(key).append('=').append(value);
    }
    return header.toString();
  }

  /** The pieces of a text between commas, a last empty one that only ends the text left out. */
  private static List<String> pieces(String text) {
    if (text.isEmpty()) {
      return new ArrayList<>();
    }
    List<String> pieces = new ArrayList<>(List.of(text.split(",", -1)));
    if (pieces.get(pieces.size() - 1).isEmpty()) {
      pieces.remove(pieces.size() - 1);
    }
    return pieces;
  }

  private static String trimmed(String piece) {
    int from = 0;
    int to = piece.length();
    while (from < to && isBlank(piece.charAt(from))) {
      from++;
    }
    while (to > from && isBlank(piece.charAt(to - 1))) {
      to--;
    }
    return piece.substring(from, to);
  }

  private static boolean isBlank(char character) {
    return character == ' ' || character == '\t';
  }

  private static String withoutLeadingEquals(String text) {
    int from = 0;
    while (from < text.length() && text.charAt(from) == '=') {
      from++;
    }
    return text.substring(from);
  }

  private static boolean validKey(String key) {
    byte[] bytes = key.getBytes(StandardCharsets.UTF_8);
    if (bytes.length > MAX_BYTES) {
      return false;
    }
    int vendorStart = -1;
    for (int at = 0; at < bytes.length; at++) {
      byte current = bytes[at];
      boolean plain = lowerOrDigit(current);
      if (!(plain || isMark(current) || current == '@')) {
        return false;
      }
      if (at == 0 && !plain) {
        return false;
      }
      if (current == '@') {
        if (vendorStart >= 0 || at + VENDOR_BYTES + 1 < bytes.length) {
          return false;
        }
        vendorStart = at;
      } else if (vendorStart >= 0 && at == vendorStart + 1 && !plain) {
        return false;
      }
    }
    return true;
  }

  private static boolean lowerOrDigit(byte current) {
    return (current >= 'a' && current <= 'z') || (current >= '0' && current <= '9');
  }

  private static boolean isMark(byte current) {
    return current == '_' || current == '-' || current == '*' || current == '/';
  }

  private static boolean validValue(String value) {
    return value.getBytes(StandardCharsets.UTF_8).length <= MAX_BYTES
        && value.indexOf(',') < 0
        && value.indexOf('=') < 0;
  }
}
