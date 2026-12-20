package io.github.naharoo.ostrel.sdk;

/**
 * The id the node gave a registration: {@code r_} and a lowercase, hyphenated version 7 UUID.
 *
 * @param value the text of the id
 */
record RegId(String value) {
  private static final String PREFIX = "r_";
  private static final int UUID_LENGTH = 36;

  /**
   * Reads a registration id.
   *
   * @throws IllegalArgumentException if the text is none, saying why
   */
  static RegId parse(String text) {
    if (text.isEmpty()) {
      throw new IllegalArgumentException("identifier is empty");
    }
    if (text.codePoints().anyMatch(Character::isWhitespace)) {
      throw new IllegalArgumentException("identifier contains whitespace");
    }
    if (!text.startsWith(PREFIX)) {
      throw new IllegalArgumentException("identifier must start with `" + PREFIX + "`");
    }
    String uuid = text.substring(PREFIX.length());
    if (!isCanonical(uuid)) {
      throw new IllegalArgumentException(
          "identifier must continue with a lowercase, hyphenated UUID");
    }
    int version = Character.digit(uuid.charAt(14), 16);
    if (version != 7) {
      throw new IllegalArgumentException(
          "identifier must hold a version 7 UUID, found version " + version);
    }
    if ("89ab".indexOf(uuid.charAt(19)) < 0) {
      throw new IllegalArgumentException("identifier must hold an RFC 9562 variant UUID");
    }
    return new RegId(text);
  }

  private static boolean isCanonical(String uuid) {
    if (uuid.length() != UUID_LENGTH) {
      return false;
    }
    for (int index = 0; index < UUID_LENGTH; index++) {
      char character = uuid.charAt(index);
      boolean hyphen = index == 8 || index == 13 || index == 18 || index == 23;
      if (hyphen ? character != '-' : !isLowercaseHex(character)) {
        return false;
      }
    }
    return true;
  }

  private static boolean isLowercaseHex(char character) {
    return (character >= '0' && character <= '9') || (character >= 'a' && character <= 'f');
  }

  @Override
  public String toString() {
    return value;
  }
}
