package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.BaggageText.Member;
import io.github.naharoo.ostrel.sdk.wire.TraceContext;
import java.util.Collections;
import java.util.List;
import java.util.Optional;
import java.util.SortedMap;
import java.util.TreeMap;

/**
 * The trace a handler runs in: the trace id of a valid version 00 {@code traceparent}, and the
 * baggage the caller's context carried, decoded.
 */
public final class HandlerTrace {
  private static final String NONE_ID = "0".repeat(32);
  private static final String NO_SPAN = "0".repeat(16);

  /** The span of the caller a valid {@code traceparent} names, and the trace state it came with. */
  record Remote(String traceId, String spanId, int flags, String tracestate) {}

  private final Optional<Remote> remote;
  private final String baggageHeader;
  private final List<Member> members;
  private final SortedMap<String, String> baggage;

  private HandlerTrace(Optional<Remote> remote, String baggageHeader, List<Member> members) {
    this.remote = remote;
    this.baggageHeader = baggageHeader;
    this.members = List.copyOf(members);
    SortedMap<String, String> byKey = new TreeMap<>();
    members.forEach(member -> byKey.put(member.key(), member.value()));
    this.baggage = Collections.unmodifiableSortedMap(byKey);
  }

  static HandlerTrace none() {
    return new HandlerTrace(Optional.empty(), "", List.of());
  }

  static HandlerTrace of(TraceContext wire) {
    return new HandlerTrace(
        remoteOf(wire.getTraceparent(), wire.getTracestate()),
        wire.getBaggage(),
        BaggageText.decode(wire.getBaggage()));
  }

  /**
   * The trace id, 32 lower-case hex digits.
   *
   * @return the id, or empty when the invocation carried no valid {@code traceparent}
   */
  public Optional<String> traceId() {
    return remote.map(Remote::traceId);
  }

  /**
   * The baggage of the caller's context, by name.
   *
   * @return the decoded values
   */
  public SortedMap<String, String> baggage() {
    return baggage;
  }

  /** The span of the caller, if the invocation named a valid one. */
  Optional<Remote> remote() {
    return remote;
  }

  /** The baggage header as the invocation carried it, which a call made inside may forward. */
  String baggageHeader() {
    return baggageHeader;
  }

  /** The members of the baggage that could be read, in the order they came in. */
  List<Member> members() {
    return members;
  }

  private static Optional<Remote> remoteOf(String traceparent, String tracestate) {
    String[] fields = traceparent.split("-", -1);
    if (fields.length != 4 || !fields[0].equals("00")) {
      return Optional.empty();
    }
    boolean wellFormed =
        lowerHex(fields[1], 32) && lowerHex(fields[2], 16) && lowerHex(fields[3], 2);
    if (!wellFormed || fields[1].equals(NONE_ID) || fields[2].equals(NO_SPAN)) {
      return Optional.empty();
    }
    return Optional.of(
        new Remote(
            fields[1],
            fields[2],
            Integer.parseInt(fields[3], 16),
            Tracestate.normalized(tracestate)));
  }

  private static boolean lowerHex(String text, int length) {
    return text.length() == length
        && text.chars().allMatch(c -> (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'));
  }
}
