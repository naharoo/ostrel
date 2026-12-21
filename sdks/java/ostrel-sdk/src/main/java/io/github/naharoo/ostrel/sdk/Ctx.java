package io.github.naharoo.ostrel.sdk;

import java.time.Duration;
import java.time.Instant;
import java.util.List;
import java.util.Optional;
import java.util.OptionalInt;
import java.util.SortedMap;

/**
 * What a handler is told about the invocation it serves, and the one thing it tells back while it
 * runs. The runtime builds one from each invocation; no handler can build its own.
 */
public final class Ctx {
  private static final int MAX_PERCENT = 100;
  private static final int MAX_PROGRESS_MESSAGE_CHARACTERS = 256;
  private static final System.Logger LOG = System.getLogger(Ctx.class.getName());

  private final CallDetails details;
  private final StopSignal stop;
  private final ProgressSlot progress;

  Ctx(CallDetails details, StopSignal stop, ProgressSlot progress) {
    this.details = details;
    this.stop = stop;
    this.progress = progress;
  }

  /**
   * The call the invocation belongs to.
   *
   * @return the call id
   */
  public String callId() {
    return details.attempt().callId();
  }

  /**
   * The branch of a Broadcast the invocation belongs to, empty for a unicast call.
   *
   * @return the group, or empty
   */
  public String branch() {
    return details.attempt().branch();
  }

  /**
   * The number of the attempt, from 1.
   *
   * @return the attempt
   */
  public int attempt() {
    return details.attempt().attempt();
  }

  /**
   * The op invoked.
   *
   * @return the op id
   */
  public String op() {
    return details.op().toString();
  }

  /**
   * The key the call is deduplicated on.
   *
   * @return the key, or empty when the call has none
   */
  public Optional<String> idempotencyKey() {
    return details.idempotencyKey();
  }

  /**
   * When the call ends whatever happens, or when the attempt does if that is sooner.
   *
   * @return the deadline
   */
  public Instant deadline() {
    return details.deadline();
  }

  /**
   * When this attempt ends if the op's attempt timeout is what ends it, whether or not the call's
   * own deadline comes first.
   *
   * @return the moment, or empty where the op has no attempt timeout
   */
  public Optional<Instant> attemptDeadline() {
    return details.attemptDeadline();
  }

  /**
   * The fully-qualified protobuf names of the errors the op declares, in the order the contract
   * lists them.
   *
   * @return the names
   */
  public List<String> declaredErrors() {
    return details.declaredErrors();
  }

  /**
   * The fully-qualified protobuf name of the op's request message, as the node read it from the
   * revision the call was admitted under.
   *
   * @return the name, empty where the node could not read it
   */
  public String requestType() {
    return details.requestType();
  }

  /**
   * The fully-qualified protobuf name of the op's response message.
   *
   * @return the name, empty where the node could not read it
   */
  public String responseType() {
    return details.responseType();
  }

  /**
   * The client that made the call.
   *
   * @return the client
   */
  public Identity client() {
    return details.client();
  }

  /**
   * The end user the call is made for.
   *
   * @return the user, or empty when the call is not made for one
   */
  public Optional<Identity> user() {
    return details.user();
  }

  /**
   * The tenant the call belongs to.
   *
   * @return the tenant, empty when it belongs to none
   */
  public String tenant() {
    return details.tenant();
  }

  /**
   * The metadata of the call, ordered by name.
   *
   * @return the metadata
   */
  public SortedMap<String, String> metadata() {
    return details.metadata();
  }

  /**
   * The token of the end user the call is made for, when the op forwards it.
   *
   * @return the token, or empty
   */
  public Optional<ForwardedToken> forwardedToken() {
    return details.forwardedToken();
  }

  /**
   * The trace the caller sent, as the trace id and the decoded baggage, for a handler that wants
   * them without OpenTelemetry. The handler also runs in an OpenTelemetry context that continues
   * this trace.
   *
   * @return the trace and baggage the caller's context carried
   */
  public HandlerTrace trace() {
    return details.trace();
  }

  /**
   * Whether the attempt is being stopped.
   *
   * @return whether a reason was given
   */
  public boolean isCancelled() {
    return stop.why().isPresent();
  }

  /**
   * Why the attempt is being stopped, once it is.
   *
   * @return the reason, or empty while it is not
   */
  public Optional<Cancelled> cancellation() {
    return stop.why();
  }

  /**
   * The error a handler throws to report that it stopped because the call was cancelled, whatever
   * the op declares. It is sent as it is, also when nothing cancelled the attempt: the node decides
   * what a cancellation nobody asked for ends the call with.
   *
   * @return the exception
   */
  public HandlerException cancelledError() {
    return HandlerException.cancelled();
  }

  /**
   * Waits until the attempt is stopped, whether by a cancel, by its deadline, because the node no
   * longer holds it or because the responder is shutting down.
   *
   * @return why
   * @throws java.util.concurrent.CancellationException if the thread is interrupted while it waits,
   *     which keeps its interrupt
   */
  public Cancelled awaitCancelled() {
    return stop.await();
  }

  /**
   * Waits at most {@code bound} until the attempt is stopped.
   *
   * @param bound the longest to wait
   * @return why, or empty when the bound passed first
   * @throws java.util.concurrent.CancellationException if the thread is interrupted while it waits,
   *     which keeps its interrupt
   */
  public Optional<Cancelled> awaitCancelled(Duration bound) {
    return stop.await(bound);
  }

  /**
   * Tells the node how far the handler is, from 0 to 100. The report is sent at once, and at most
   * once a second per attempt: reports in between are replaced by the latest. A report the node
   * would refuse, a percentage over 100 or a message longer than 256 characters, is dropped and the
   * first of an invocation is logged; the handler has nothing to do about it.
   *
   * @param percent how far, from 0
   * @param message what the handler is doing
   * @throws IllegalArgumentException if the percentage is negative
   */
  public void progress(int percent, String message) {
    if (percent < 0) {
      throw new IllegalArgumentException("a progress of " + percent + " percent is negative");
    }
    report(OptionalInt.of(percent), message);
  }

  /**
   * Tells the node what the handler is doing, without saying how far it is.
   *
   * @param message what the handler is doing
   */
  public void progress(String message) {
    report(OptionalInt.empty(), message);
  }

  private void report(OptionalInt percent, String message) {
    if (percent.isPresent() && percent.getAsInt() > MAX_PERCENT) {
      refused("a progress of " + percent.getAsInt() + " percent is more than " + MAX_PERCENT);
      return;
    }
    int characters = message.codePointCount(0, message.length());
    if (characters > MAX_PROGRESS_MESSAGE_CHARACTERS) {
      refused(
          "a progress message of "
              + characters
              + " characters is longer than the "
              + MAX_PROGRESS_MESSAGE_CHARACTERS
              + " allowed");
      return;
    }
    progress.record(new Progress(percent, message));
  }

  private void refused(String why) {
    if (progress.firstRefusal()) {
      LOG.log(
          System.Logger.Level.WARNING,
          "a progress report of the call "
              + callId()
              + " was dropped: "
              + why
              + "; the reports of this invocation that are refused later are dropped without a log");
    }
  }
}
