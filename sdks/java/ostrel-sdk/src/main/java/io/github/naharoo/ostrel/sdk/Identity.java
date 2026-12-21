package io.github.naharoo.ostrel.sdk;

import java.util.Collections;
import java.util.Optional;
import java.util.SortedMap;
import java.util.TreeMap;

/** A client or an end user, as the node identified it. */
public final class Identity {
  private final String id;
  private final SortedMap<String, String> labels;
  private final Attributes attributes;

  private Identity(String id, SortedMap<String, String> labels, Attributes attributes) {
    this.id = id;
    this.labels = Collections.unmodifiableSortedMap(labels);
    this.attributes = attributes;
  }

  static Identity of(io.github.naharoo.ostrel.sdk.wire.Identity wire) {
    Attributes attributes = Attributes.of(wire.getAttributesMap());
    return new Identity(
        wire.getId(),
        new TreeMap<>(wire.getLabelsMap()),
        wire.getAttributesMap().isEmpty() ? null : attributes);
  }

  /**
   * The id the node knows the identity by.
   *
   * @return the id
   */
  public String id() {
    return id;
  }

  /**
   * The labels of the identity, ordered by whole name.
   *
   * @return the labels
   */
  public SortedMap<String, String> labels() {
    return labels;
  }

  /**
   * The attributes the node resolved, when it resolved any.
   *
   * @return the attributes, or empty
   */
  public Optional<Attributes> attributes() {
    return Optional.ofNullable(attributes);
  }

  @Override
  public boolean equals(Object other) {
    return other instanceof Identity same
        && id.equals(same.id)
        && labels.equals(same.labels)
        && attributes().equals(same.attributes());
  }

  @Override
  public int hashCode() {
    return id.hashCode();
  }

  @Override
  public String toString() {
    return "Identity[" + id + "]";
  }
}
