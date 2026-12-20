package io.github.naharoo.ostrel.sdk;

/**
 * The content hash of a contract's canonical descriptor set: {@code sha256:} and 64 lowercase hex
 * digits.
 *
 * @param value the text of the hash
 */
record ContentHash(String value) {
  private static final String ALGORITHM_PREFIX = "sha256:";
  private static final int DIGEST_LENGTH = 64;

  /**
   * Reads a content hash.
   *
   * @throws IllegalArgumentException if the text is none, saying why
   */
  static ContentHash parse(String text) {
    if (!text.startsWith(ALGORITHM_PREFIX)) {
      throw new IllegalArgumentException("content hash must start with `" + ALGORITHM_PREFIX + "`");
    }
    String digest = text.substring(ALGORITHM_PREFIX.length());
    for (int position = 0; position < digest.length(); position++) {
      char character = digest.charAt(position);
      boolean hex =
          (character >= '0' && character <= '9') || (character >= 'a' && character <= 'f');
      if (!hex) {
        throw new IllegalArgumentException(
            "content hash digest may contain only lowercase hex digits, found '"
                + character
                + "' at character "
                + position);
      }
    }
    if (digest.length() != DIGEST_LENGTH) {
      throw new IllegalArgumentException(
          "content hash digest is "
              + digest.length()
              + " characters long, expected "
              + DIGEST_LENGTH);
    }
    return new ContentHash(text);
  }

  @Override
  public String toString() {
    return value;
  }
}
