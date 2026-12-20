package io.github.naharoo.ostrel.sdk;

import java.nio.charset.StandardCharsets;
import java.util.Collections;
import java.util.List;
import java.util.SortedMap;
import java.util.TreeMap;

/**
 * The labels ({@code version}, {@code zone}, {@code pod}, ...) a responder instance declares in a
 * {@code Register}, checked against the bounds a node holds it to, and ordered by whole name. The
 * node checks the same bounds, so a label this refuses is one the node would have refused the
 * {@code Register} for.
 */
final class InstanceLabels {
  /** The most labels an instance may declare. */
  static final int MAX_LABELS = 16;

  /** The longest label, name and value together, in bytes. */
  static final int MAX_LABEL_BYTES = 256;

  /** One label. */
  record Label(String name, String value) {}

  private final SortedMap<String, String> labels;

  private InstanceLabels(SortedMap<String, String> labels) {
    this.labels = Collections.unmodifiableSortedMap(labels);
  }

  /**
   * Checks the labels an instance declares.
   *
   * @throws RegistrationException if there are too many, one has no name or is too long, or a name
   *     is declared twice
   */
  static InstanceLabels declared(List<Label> labels) {
    if (labels.size() > MAX_LABELS) {
      throw new RegistrationException(
          RegistrationException.Kind.LABELS_TOO_MANY,
          "a responder instance declares "
              + labels.size()
              + " labels, more than the "
              + MAX_LABELS
              + " allowed");
    }
    SortedMap<String, String> declared = new TreeMap<>();
    for (Label label : labels) {
      if (label.name().isEmpty()) {
        throw new RegistrationException(
            RegistrationException.Kind.LABEL_NAME_EMPTY, "an instance label has no name");
      }
      int bytes =
          label.name().getBytes(StandardCharsets.UTF_8).length
              + label.value().getBytes(StandardCharsets.UTF_8).length;
      if (bytes > MAX_LABEL_BYTES) {
        throw new RegistrationException(
            RegistrationException.Kind.LABEL_TOO_LONG,
            "the instance label `"
                + label.name()
                + "` is "
                + bytes
                + " bytes long, longer than the "
                + MAX_LABEL_BYTES
                + " allowed");
      }
      if (declared.put(label.name(), label.value()) != null) {
        throw new RegistrationException(
            RegistrationException.Kind.LABEL_DECLARED_TWICE,
            "the instance label `" + label.name() + "` is declared twice");
      }
    }
    return new InstanceLabels(declared);
  }

  /** The labels, ordered by whole name. */
  SortedMap<String, String> asMap() {
    return labels;
  }
}
