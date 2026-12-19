package io.github.naharoo.ostrel.sdk;

import java.util.regex.Pattern;

/**
 * Identifies a call: {@code c_} and a lowercase, hyphenated version 7 UUID. Only that canonical
 * text is accepted, so equal ids have equal text.
 */
public final class CallId {
  private static final String PREFIX = "c_";
  private static final Pattern UUID_V7 =
      Pattern.compile("[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}");

  private final String value;

  private CallId(String value) {
    this.value = value;
  }

  /**
   * The call id {@code text} names.
   *
   * @param text the id as text
   * @return the id
   * @throws IllegalArgumentException if the text is no call id
   */
  public static CallId parse(String text) {
    if (text.isEmpty()) {
      throw new IllegalArgumentException("a call id is empty");
    }
    if (text.chars().anyMatch(Character::isWhitespace)) {
      throw new IllegalArgumentException("a call id contains whitespace");
    }
    if (!text.startsWith(PREFIX)) {
      throw new IllegalArgumentException("a call id must start with `c_`");
    }
    if (!UUID_V7.matcher(text.substring(PREFIX.length())).matches()) {
      throw new IllegalArgumentException(
          "a call id must continue with a lowercase, hyphenated version 7 UUID");
    }
    return new CallId(text);
  }

  /**
   * The id as text.
   *
   * @return the text
   */
  public String value() {
    return value;
  }

  @Override
  public boolean equals(Object other) {
    return other instanceof CallId id && id.value.equals(value);
  }

  @Override
  public int hashCode() {
    return value.hashCode();
  }

  @Override
  public String toString() {
    return value;
  }
}
