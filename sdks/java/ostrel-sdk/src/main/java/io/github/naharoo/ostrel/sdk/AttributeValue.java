package io.github.naharoo.ostrel.sdk;

import java.util.List;
import java.util.Optional;

/** One value of an attribute, in the type the node resolved it to. */
public sealed interface AttributeValue {
  /**
   * A flag.
   *
   * @param value the flag
   */
  record Bool(boolean value) implements AttributeValue {}

  /**
   * A 64-bit integer, exact whatever its size.
   *
   * @param value the integer
   */
  record Int(long value) implements AttributeValue {}

  /**
   * A text.
   *
   * @param value the text
   */
  record Text(String value) implements AttributeValue {}

  /**
   * A list of texts.
   *
   * @param values the texts
   */
  record TextList(List<String> values) implements AttributeValue {
    /** Takes a copy, so that no one changes what the node said. */
    public TextList {
      values = List.copyOf(values);
    }
  }

  /**
   * The value as a flag.
   *
   * @return the flag, or empty when the value is of another type
   */
  default Optional<Boolean> asBool() {
    return this instanceof Bool bool ? Optional.of(bool.value()) : Optional.empty();
  }

  /**
   * The value as an integer.
   *
   * @return the integer, or empty when the value is of another type
   */
  default Optional<Long> asInt() {
    return this instanceof Int number ? Optional.of(number.value()) : Optional.empty();
  }

  /**
   * The value as a text.
   *
   * @return the text, or empty when the value is of another type
   */
  default Optional<String> asText() {
    return this instanceof Text text ? Optional.of(text.value()) : Optional.empty();
  }

  /**
   * The value as a list of texts.
   *
   * @return the texts, or empty when the value is of another type
   */
  default Optional<List<String>> asTextList() {
    return this instanceof TextList list ? Optional.of(list.values()) : Optional.empty();
  }
}
