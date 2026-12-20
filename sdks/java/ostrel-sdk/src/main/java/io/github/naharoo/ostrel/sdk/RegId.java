package io.github.naharoo.ostrel.sdk;

/**
 * The id the node gave a registration: {@code r_} and a lowercase, hyphenated version 7 UUID.
 *
 * @param value the text of the id
 */
record RegId(String value) {
  static RegId parse(String text) {
    return new RegId(text);
  }

  @Override
  public String toString() {
    return value;
  }
}
