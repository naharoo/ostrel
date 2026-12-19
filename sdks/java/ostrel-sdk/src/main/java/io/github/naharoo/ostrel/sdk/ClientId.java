package io.github.naharoo.ostrel.sdk;

/**
 * Identifies the client a caller authenticates as, such as {@code
 * system:serviceaccount:payments:billing-worker}.
 *
 * @param value the id: not empty, without whitespace
 */
public record ClientId(String value) {
  /** Checks the id. */
  public ClientId {
    if (value.isEmpty()) {
      throw new ConfigException(ConfigException.Kind.CLIENT_ID_EMPTY, "a client id is empty");
    }
    if (value.chars().anyMatch(Character::isWhitespace)) {
      throw new ConfigException(
          ConfigException.Kind.CLIENT_ID_WHITESPACE, "a client id contains whitespace");
    }
  }

  /**
   * The client id {@code text} names.
   *
   * @param text the id
   * @return the id
   */
  public static ClientId parse(String text) {
    return new ClientId(text);
  }

  @Override
  public String toString() {
    return value;
  }
}
