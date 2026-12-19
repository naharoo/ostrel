package io.github.naharoo.ostrel.sdk;

import java.util.List;

/**
 * The optional features of the Gateway protocol this runtime uses, as the {@code
 * ostrel-capabilities} metadata of each rpc lists them. A node matches the entries exactly, so each
 * list is sorted and the list of a Session is the one its Hello carries.
 */
final class Capabilities {
  private static final String CALLER = "attach,cancel_by_key,moved,progress";
  private static final String BROADCAST_CALLER = "attach,broadcast,cancel_by_key,moved,progress";

  /** What an rpc lists when it opens the stream of a streaming call. */
  static final String STREAMING_CALL = "streams";

  /** What a responder lists in its Hello and in the metadata of its Session rpc. */
  static final List<String> RESPONDER = List.of("drain_ack", "progress", "resume", "streams");

  private Capabilities() {}

  /** What an rpc lists when the handle that reads its stream follows {@code following}. */
  static String forCall(Following following) {
    return switch (following) {
      case RESULT -> CALLER;
      case BRANCHES -> BROADCAST_CALLER;
    };
  }

  static String responderHeader() {
    return String.join(",", RESPONDER);
  }
}
