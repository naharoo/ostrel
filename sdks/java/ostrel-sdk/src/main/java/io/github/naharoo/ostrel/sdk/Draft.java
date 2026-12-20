package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.InstanceLabels.Label;
import java.time.Duration;
import java.util.ArrayList;
import java.util.List;

/** What the builder of a responder was given for one registration, before any of it is checked. */
final class Draft {
  /** How long a draining responder waits for its handlers unless told otherwise. */
  static final Duration DEFAULT_DRAIN_TIMEOUT = Duration.ofSeconds(30);

  String group;
  List<String> only;
  Integer capacity;
  Duration drainTimeout = DEFAULT_DRAIN_TIMEOUT;
  List<Label> labels = new ArrayList<>();

  Draft copy() {
    Draft copy = new Draft();
    copy.group = group;
    copy.only = only == null ? null : List.copyOf(only);
    copy.capacity = capacity;
    copy.drainTimeout = drainTimeout;
    copy.labels = new ArrayList<>(labels);
    return copy;
  }
}
