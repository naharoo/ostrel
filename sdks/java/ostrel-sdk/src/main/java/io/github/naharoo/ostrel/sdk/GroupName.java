package io.github.naharoo.ostrel.sdk;

/**
 * The group a responder serves in: up to 63 characters of lowercase ASCII letters, digits, {@code
 * .}, {@code _} and {@code -}, starting with a letter or digit.
 *
 * @param value the name
 */
record GroupName(String value) {
  static GroupName parse(String text) {
    return new GroupName(text);
  }

  @Override
  public String toString() {
    return value;
  }
}
