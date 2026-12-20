package io.github.naharoo.ostrel.sdk;

import java.nio.charset.StandardCharsets;

/**
 * The group a responder serves in: up to 63 bytes of lowercase ASCII letters, digits, {@code .},
 * {@code _} and {@code -}, starting with a letter or digit.
 *
 * @param value the name
 */
record GroupName(String value) {
  private static final int MAX_LENGTH = 63;

  /**
   * Reads a group name.
   *
   * @throws IllegalArgumentException if the text is none, saying why
   */
  static GroupName parse(String text) {
    if (text.isEmpty()) {
      throw new IllegalArgumentException("group name is empty");
    }
    int length = text.getBytes(StandardCharsets.UTF_8).length;
    if (length > MAX_LENGTH) {
      throw new IllegalArgumentException(
          "group name is " + length + " bytes long, longer than " + MAX_LENGTH);
    }
    int first = text.codePointAt(0);
    if (!isFirst(first)) {
      throw new IllegalArgumentException(
          "group name must start with a lowercase ASCII letter or digit, found '"
              + new String(Character.toChars(first))
              + "'");
    }
    int position = Character.charCount(first);
    int index = position;
    while (index < text.length()) {
      int next = text.codePointAt(index);
      if (!(isFirst(next) || next == '.' || next == '_' || next == '-')) {
        throw new IllegalArgumentException(
            "group name may contain only lowercase ASCII letters, digits, `.`, `_` and `-`, found '"
                + new String(Character.toChars(next))
                + "' at byte "
                + text.substring(0, index).getBytes(StandardCharsets.UTF_8).length);
      }
      index += Character.charCount(next);
    }
    return new GroupName(text);
  }

  private static boolean isFirst(int character) {
    return (character >= 'a' && character <= 'z') || (character >= '0' && character <= '9');
  }

  @Override
  public String toString() {
    return value;
  }
}
