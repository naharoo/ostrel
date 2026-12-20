package io.github.naharoo.ostrel.sdk;

import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collection;
import java.util.Comparator;
import java.util.List;
import java.util.Optional;

/**
 * The baggage header of a call, as the Rust SDK reads and writes it: members split on commas, a
 * member's properties kept as the text they came in and never read, a value percent-encoded on the
 * way out and decoded on the way in, and a member that cannot be read dropped by itself.
 */
final class BaggageText {
  private static final String TOKEN_MARKS = "!#$%&'*+-.^_`|~";

  /**
   * One member of a baggage.
   *
   * @param key the key, an HTTP token that is never decoded
   * @param value the value, decoded
   * @param properties the properties as they came in, empty for none
   */
  record Member(String key, String value, String properties) {}

  /** The order members are written in: by key, then value, then properties, as UTF-8 compares. */
  static final Comparator<Member> ORDER =
      Comparator.comparing(Member::key, BaggageText::compareAsUtf8)
          .thenComparing(Member::value, BaggageText::compareAsUtf8)
          .thenComparing(Member::properties, BaggageText::compareAsUtf8);

  private BaggageText() {}

  /** The members a header holds in the order they came in, those that cannot be read dropped. */
  static List<Member> decode(String header) {
    List<Member> members = new ArrayList<>();
    if (header.isEmpty()) {
      return members;
    }
    for (String text : header.split(",", -1)) {
      int semicolon = text.indexOf(';');
      String pair = semicolon < 0 ? text : text.substring(0, semicolon);
      String properties = semicolon < 0 ? "" : trimmed(text.substring(semicolon + 1));
      int equals = pair.indexOf('=');
      if (equals < 0) {
        continue;
      }
      String key = trimmed(pair.substring(0, equals));
      Optional<String> value = percentDecoded(trimmed(pair.substring(equals + 1)));
      if (isToken(key) && value.isPresent()) {
        members.add(new Member(key, value.get(), properties));
      }
    }
    return members;
  }

  /** The header of members: sorted, values percent-encoded, and a key that is no token left out. */
  static String encode(Collection<Member> members) {
    return members.stream()
        .filter(member -> isToken(member.key()))
        .sorted(ORDER)
        .map(member ->
            member.key()
                + "="
                + percentEncoded(member.value())
                + (member.properties().isEmpty() ? "" : ";" + member.properties()))
        .collect(java.util.stream.Collectors.joining(","));
  }

  static boolean isToken(String text) {
    return !text.isEmpty()
        && text.chars()
            .allMatch(c ->
                (c >= '0' && c <= '9')
                    || (c >= 'a' && c <= 'z')
                    || (c >= 'A' && c <= 'Z')
                    || TOKEN_MARKS.indexOf(c) >= 0);
  }

  /** The text with everything but letters, digits and {@code -._~} as upper-case {@code %XX}. */
  static String percentEncoded(String text) {
    StringBuilder encoded = new StringBuilder(text.length());
    for (byte current : text.getBytes(StandardCharsets.UTF_8)) {
      boolean plain =
          (current >= '0' && current <= '9')
              || (current >= 'a' && current <= 'z')
              || (current >= 'A' && current <= 'Z')
              || current == '-'
              || current == '.'
              || current == '_'
              || current == '~';
      if (plain) {
        encoded.append((char) current);
      } else {
        encoded.append('%').append(String.format("%02X", current & 0xff));
      }
    }
    return encoded.toString();
  }

  /** The text with its {@code %XX} decoded as UTF-8, or nothing when it is not that. */
  static Optional<String> percentDecoded(String text) {
    ByteArrayOutputStream bytes = new ByteArrayOutputStream();
    byte[] input = text.getBytes(StandardCharsets.UTF_8);
    for (int at = 0; at < input.length; at++) {
      if (input[at] == '%') {
        if (at + 2 >= input.length) {
          return Optional.empty();
        }
        int high = hexDigit(input[at + 1]);
        int low = hexDigit(input[at + 2]);
        if (high < 0 || low < 0) {
          return Optional.empty();
        }
        bytes.write(high * 16 + low);
        at += 2;
      } else {
        bytes.write(input[at]);
      }
    }
    try {
      return Optional.of(
          StandardCharsets.UTF_8
              .newDecoder()
              .onMalformedInput(CodingErrorAction.REPORT)
              .onUnmappableCharacter(CodingErrorAction.REPORT)
              .decode(ByteBuffer.wrap(bytes.toByteArray()))
              .toString());
    } catch (CharacterCodingException notText) {
      return Optional.empty();
    }
  }

  private static int hexDigit(byte current) {
    if (current >= '0' && current <= '9') {
      return current - '0';
    }
    if (current >= 'a' && current <= 'f') {
      return current - 'a' + 10;
    }
    if (current >= 'A' && current <= 'F') {
      return current - 'A' + 10;
    }
    return -1;
  }

  /** Trims what Unicode calls white space, as the Rust SDK does. */
  private static String trimmed(String text) {
    int from = 0;
    int to = text.length();
    while (from < to && isWhiteSpace(text.codePointAt(from))) {
      from += Character.charCount(text.codePointAt(from));
    }
    while (to > from && isWhiteSpace(text.codePointBefore(to))) {
      to -= Character.charCount(text.codePointBefore(to));
    }
    return text.substring(from, to);
  }

  private static boolean isWhiteSpace(int codePoint) {
    return (codePoint >= 0x09 && codePoint <= 0x0d)
        || codePoint == 0x20
        || codePoint == 0x85
        || codePoint == 0xa0
        || codePoint == 0x1680
        || (codePoint >= 0x2000 && codePoint <= 0x200a)
        || codePoint == 0x2028
        || codePoint == 0x2029
        || codePoint == 0x202f
        || codePoint == 0x205f
        || codePoint == 0x3000;
  }

  private static int compareAsUtf8(String left, String right) {
    return java.util.Arrays.compareUnsigned(
        left.getBytes(StandardCharsets.UTF_8), right.getBytes(StandardCharsets.UTF_8));
  }
}
