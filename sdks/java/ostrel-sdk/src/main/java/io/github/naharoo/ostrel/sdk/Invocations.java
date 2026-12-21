package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.Timestamp;
import io.github.naharoo.ostrel.sdk.wire.ExchangePattern;
import io.github.naharoo.ostrel.sdk.wire.Invocation;
import io.github.naharoo.ostrel.sdk.wire.StreamLimits;
import java.time.DateTimeException;
import java.time.Duration;
import java.time.Instant;
import java.util.Optional;
import java.util.TreeMap;

/** Reads the invocation of a node into what a handler is run with, or says what is unreadable. */
final class Invocations {
  private Invocations() {}

  static Served read(Invocation invocation) {
    Optional<RegId> named = regIdOf(invocation.getRegId());
    if (!invocation.hasRef()) {
      return unreadable(
          Optional.empty(),
          named,
          UnreadableInvocation.Fault.NO_ATTEMPT,
          "the invocation names no attempt");
    }
    AttemptKey attempt;
    try {
      attempt = AttemptKey.parse(invocation.getRef());
    } catch (IllegalArgumentException unreadable) {
      return unreadable(
          Optional.empty(),
          named,
          UnreadableInvocation.Fault.ATTEMPT_UNREADABLE,
          "the invocation names `" + unreadable.getMessage() + "`, which is no attempt");
    }
    OpId op;
    try {
      op = OpId.parse(invocation.getOp());
    } catch (IllegalArgumentException unreadable) {
      return unreadable(
          Optional.of(attempt),
          named,
          UnreadableInvocation.Fault.OP_UNREADABLE,
          "the invocation names `" + invocation.getOp() + "`, which is no op");
    }
    if (named.isEmpty()) {
      return unreadable(
          Optional.of(attempt),
          named,
          UnreadableInvocation.Fault.REGISTRATION_UNREADABLE,
          "the invocation names `" + invocation.getRegId() + "`, which is no registration");
    }
    if (!invocation.hasDeadline()) {
      return unreadable(
          Optional.of(attempt),
          named,
          UnreadableInvocation.Fault.NO_DEADLINE,
          "the invocation names no deadline");
    }
    Optional<Instant> deadline = timeOf(invocation.getDeadline());
    Optional<Instant> own =
        invocation.hasAttemptDeadline()
            ? timeOf(invocation.getAttemptDeadline())
            : Optional.empty();
    if (deadline.isEmpty() || (invocation.hasAttemptDeadline() && own.isEmpty())) {
      return unreadable(
          Optional.of(attempt),
          named,
          UnreadableInvocation.Fault.DEADLINE_NOT_A_TIME,
          "a deadline of the invocation is no time");
    }
    Optional<Duration> timeLeft = Optional.empty();
    if (invocation.hasTimeLeft()) {
      Duration left = Durations.ofProto(invocation.getTimeLeft());
      if (left.isNegative()) {
        return unreadable(
            Optional.of(attempt),
            named,
            UnreadableInvocation.Fault.TIME_LEFT_NEGATIVE,
            "the time the invocation says is left is negative");
      }
      timeLeft = Optional.of(left);
    }
    if (!invocation.hasClient()) {
      return unreadable(
          Optional.of(attempt),
          named,
          UnreadableInvocation.Fault.NO_CLIENT,
          "the invocation names no client");
    }
    if (invocation.getExchangePattern() == ExchangePattern.EXCHANGE_PATTERN_UNSPECIFIED
        || invocation.getExchangePattern() == ExchangePattern.UNRECOGNIZED) {
      return unreadable(
          Optional.of(attempt),
          named,
          UnreadableInvocation.Fault.EXCHANGE_PATTERN_UNREADABLE,
          "the invocation names no exchange pattern this sdk knows");
    }
    Optional<StreamKind> kind = StreamKind.of(invocation.getExchangePattern());
    if (kind.orElse(null) == StreamKind.REQUEST_STREAM && !invocation.hasPayload()) {
      return unreadable(
          Optional.of(attempt),
          named,
          UnreadableInvocation.Fault.NO_REQUEST,
          "the invocation of a request-stream carries no request");
    }
    Instant effective =
        own.isPresent() && own.get().isBefore(deadline.get()) ? own.get() : deadline.get();
    Optional<StreamStart> stream =
        kind.map(each -> streamStart(each, invocation.hasPayload(), invocation));
    CallDetails details =
        new CallDetails(
            attempt,
            op,
            effective,
            own,
            java.util.List.copyOf(invocation.getDeclaredErrorsList()),
            invocation.getRequestType(),
            invocation.getResponseType(),
            nonEmpty(invocation.getIdempotencyKey()),
            new TreeMap<>(invocation.getMetadataMap()),
            Identity.of(invocation.getClient()),
            invocation.hasUser() && !invocation.getUser().getId().isEmpty()
                ? Optional.of(Identity.of(invocation.getUser()))
                : Optional.empty(),
            invocation.getTenant(),
            nonEmpty(invocation.getForwardedToken()).map(ForwardedToken::new),
            invocation.hasTrace() ? HandlerTrace.of(invocation.getTrace()) : HandlerTrace.none());
    return new Served.Invocation(
        new Invoked(named.get(), op, invocation.getPayload(), timeLeft, stream, details));
  }

  private static StreamStart streamStart(
      StreamKind kind, boolean carriesPayload, Invocation invocation) {
    StreamLimits limits = invocation.getStream();
    boolean limited = invocation.hasStream();
    return new StreamStart(
        kind,
        kind != StreamKind.REQUEST_STREAM && carriesPayload,
        invocation.getInitialCredits(),
        invocation.getInitialCreditBytes(),
        limited ? limits.getMaxItemBytes() : -1L,
        limited ? limits.getMaxItems() : 0L);
  }

  private static Served unreadable(
      Optional<AttemptKey> attempt,
      Optional<RegId> regId,
      UnreadableInvocation.Fault fault,
      String message) {
    return new Served.Unreadable(new UnreadableInvocation(attempt, regId, fault, message));
  }

  private static Optional<RegId> regIdOf(String text) {
    try {
      return Optional.of(RegId.parse(text));
    } catch (IllegalArgumentException unreadable) {
      return Optional.empty();
    }
  }

  private static Optional<String> nonEmpty(String text) {
    return text.isEmpty() ? Optional.empty() : Optional.of(text);
  }

  private static Optional<Instant> timeOf(Timestamp timestamp) {
    try {
      return Optional.of(Instant.ofEpochSecond(timestamp.getSeconds(), timestamp.getNanos()));
    } catch (DateTimeException outOfRange) {
      return Optional.empty();
    }
  }
}
