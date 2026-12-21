package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.AttributeValue.KindCase;
import java.util.Collections;
import java.util.Map;
import java.util.Optional;
import java.util.SortedMap;
import java.util.TreeMap;

/** The attributes the node resolved for an identity, read by name and ordered by whole name. */
public final class Attributes {
  private final SortedMap<String, AttributeValue> fields;

  private Attributes(SortedMap<String, AttributeValue> fields) {
    this.fields = Collections.unmodifiableSortedMap(fields);
  }

  /**
   * The attributes of a message from the node. A value without a kind, which a node of this version
   * does not send, is left out.
   */
  static Attributes of(Map<String, io.github.naharoo.ostrel.sdk.wire.AttributeValue> wire) {
    SortedMap<String, AttributeValue> fields = new TreeMap<>();
    wire.forEach((name, value) -> {
      Optional<AttributeValue> read = read(value);
      read.ifPresent(attribute -> fields.put(name, attribute));
    });
    return new Attributes(fields);
  }

  private static Optional<AttributeValue> read(
      io.github.naharoo.ostrel.sdk.wire.AttributeValue wire) {
    KindCase kind = wire.getKindCase();
    return switch (kind) {
      case STRING_VALUE -> Optional.of(new AttributeValue.Text(wire.getStringValue()));
      case BOOL_VALUE -> Optional.of(new AttributeValue.Bool(wire.getBoolValue()));
      case INT_VALUE -> Optional.of(new AttributeValue.Int(wire.getIntValue()));
      case STRING_LIST_VALUE ->
          Optional.of(new AttributeValue.TextList(wire.getStringListValue().getValuesList()));
      case KIND_NOT_SET -> Optional.empty();
    };
  }

  /**
   * One attribute.
   *
   * @param name its name
   * @return its value, or empty when there is none of that name
   */
  public Optional<AttributeValue> get(String name) {
    return Optional.ofNullable(fields.get(name));
  }

  /**
   * How many attributes there are.
   *
   * @return the count
   */
  public int size() {
    return fields.size();
  }

  /**
   * Whether there is none.
   *
   * @return whether there are no attributes
   */
  public boolean isEmpty() {
    return fields.isEmpty();
  }

  /**
   * All of them, ordered by whole name.
   *
   * @return the attributes
   */
  public SortedMap<String, AttributeValue> asMap() {
    return fields;
  }
}
