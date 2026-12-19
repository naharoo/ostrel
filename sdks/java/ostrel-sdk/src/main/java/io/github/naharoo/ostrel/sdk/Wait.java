package io.github.naharoo.ostrel.sdk;

/**
 * A wait the client makes, named so that a test can tell which one it holds.
 *
 * @param name the name, such as {@code sdk-keepalive-silence}
 */
record Wait(String name) {
  static Wait named(String name) {
    return new Wait(name);
  }

  @Override
  public String toString() {
    return name;
  }
}
