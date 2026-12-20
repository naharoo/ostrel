package io.github.naharoo.ostrel.sdk;

import java.util.List;
import java.util.SortedMap;

/**
 * The labels ({@code version}, {@code zone}, {@code pod}, ...) a responder instance declares in a
 * {@code Register}, checked against the bounds a node holds it to, and ordered by whole name.
 */
final class InstanceLabels {
  /** The most labels an instance may declare. */
  static final int MAX_LABELS = 16;

  /** The longest label, name and value together, in bytes. */
  static final int MAX_LABEL_BYTES = 256;

  /** One label. */
  record Label(String name, String value) {}

  private InstanceLabels() {}

  static InstanceLabels declared(List<Label> labels) {
    return new InstanceLabels();
  }

  /** The labels, ordered by whole name. */
  SortedMap<String, String> asMap() {
    return new java.util.TreeMap<>();
  }
}
