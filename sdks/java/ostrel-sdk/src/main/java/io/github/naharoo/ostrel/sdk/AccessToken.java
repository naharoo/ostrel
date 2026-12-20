package io.github.naharoo.ostrel.sdk;

/**
 * The access token a client authenticates its RPCs with. Never printed, so no value formatted for a
 * log can carry it.
 */
final class AccessToken {
  private final String value;

  AccessToken(String value) {
    this.value = value;
  }

  String expose() {
    return value;
  }

  @Override
  public boolean equals(Object other) {
    return other instanceof AccessToken token && token.value.equals(value);
  }

  @Override
  public int hashCode() {
    return value.hashCode();
  }

  @Override
  public String toString() {
    return "AccessToken(<redacted>)";
  }
}
