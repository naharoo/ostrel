package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.BranchResult;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import java.util.function.Consumer;

/**
 * A Broadcast Ostrel accepted, or one that had ended when it was attached to. Branches come as
 * their frames arrive and the call is decided last, from the final frame, which lists every branch.
 * Following re-attaches through whatever breaks, as any call does, and a branch a re-attached
 * stream repeats is yielded once, because the node sends every branch to every new stream from the
 * start.
 */
final class BroadcastCall {
  private final RunningCall running;
  private final CallId callId;
  private final List<BranchResult> received = new ArrayList<>();
  private final ArrayDeque<BranchResult> unyielded = new ArrayDeque<>();
  private int carriedOn;
  private final List<String> carried = new ArrayList<>();
  private BroadcastEnd ended;

  private BroadcastCall(RunningCall running, CallId callId) {
    this.running = running;
    this.callId = callId;
  }

  /** Follows what a submission or an attachment settled. */
  static BroadcastCall of(Started started) {
    return switch (started) {
      case Started.Running running ->
          new BroadcastCall(running.running(), running.running().call().callId());
      case Started.Finished finished -> {
        BroadcastCall call = new BroadcastCall(null, null);
        call.finish(finished);
        yield call;
      }
    };
  }

  /** The call a re-attach names and a cancel selects, if Ostrel accepted it. */
  Optional<CallId> callId() {
    return Optional.ofNullable(callId);
  }

  /** The call, while it runs. */
  Optional<RunningCall> running() {
    return Optional.ofNullable(running);
  }

  private void finish(Started.Finished finished) {
    if (finished.received().isEmpty() && finished.listed().isEmpty()) {
      ended = new BroadcastEnd(finished.completion(), List.of());
      return;
    }
    received.addAll(finished.received());
    for (BranchResult frame : finished.received()) {
      unyielded.add(frame);
    }
    switch (decided(received, finished.completion(), finished.listed())) {
      case Either.Left<BroadcastEnd, ProtocolViolation> decision -> {
        ended = decision.value();
        for (BranchResult frame : finished.listed()) {
          if (received.stream().noneMatch(seen -> seen.getGroup().equals(frame.getGroup()))) {
            unyielded.add(frame);
          }
        }
      }
      case Either.Right<BroadcastEnd, ProtocolViolation> violation ->
          ended = endedAs(Completion.failed(new Interruption.Protocol(violation.value())));
    }
  }

  /**
   * The next branch to end, or nothing once the call is decided or cannot be followed any further.
   */
  synchronized Optional<BranchEnd> nextBranch(Consumer<ProgressReport> observe) {
    while (true) {
      BranchResult next = unyielded.poll();
      if (next != null) {
        return BranchEnd.of(next) instanceof Either.Left<BranchEnd, ProtocolViolation> branch
            ? Optional.of(branch.value())
            : Optional.empty();
      }
      if (ended != null) {
        return Optional.empty();
      }
      switch (running.next(observe)) {
        case RunningCall.Step.Branch branch -> {
          Optional<BranchEnd> yielded = take(branch.frame());
          if (yielded.isPresent()) {
            return yielded;
          }
        }
        case RunningCall.Step.Decided decided -> decide(decided);
        case RunningCall.Step.Over over -> end(endedAs(over.completion()));
      }
    }
  }

  /** How the call ended, with every branch of it. */
  synchronized BroadcastEnd collect(Consumer<ProgressReport> observe) {
    while (ended == null) {
      nextBranch(observe);
    }
    return ended;
  }

  /** Stops following: the stream is closed and the call is left as it is. */
  synchronized void close() {
    if (running != null) {
      running.close();
    }
  }

  private Optional<BranchEnd> take(BranchResult frame) {
    if (carriedOn != running.streams()) {
      carriedOn = running.streams();
      carried.clear();
    }
    boolean repeatedOnStream = carried.contains(frame.getGroup());
    Optional<BranchResult> seen =
        received.stream().filter(entry -> entry.getGroup().equals(frame.getGroup())).findFirst();
    if (seen.isPresent() && repeatedOnStream) {
      end(violated(ProtocolViolation.branchRepeated(frame.getGroup())));
      return Optional.empty();
    }
    if (seen.isPresent() && !seen.get().equals(frame)) {
      end(violated(ProtocolViolation.branchChanged(frame.getGroup())));
      return Optional.empty();
    }
    if (seen.isPresent()) {
      carried.add(frame.getGroup());
      return Optional.empty();
    }
    return switch (BranchEnd.of(frame)) {
      case Either.Left<BranchEnd, ProtocolViolation> branch -> {
        carried.add(frame.getGroup());
        received.add(frame);
        yield Optional.of(branch.value());
      }
      case Either.Right<BranchEnd, ProtocolViolation> violation -> {
        end(violated(violation.value()));
        yield Optional.empty();
      }
    };
  }

  private void decide(RunningCall.Step.Decided decided) {
    switch (decided(received, decided.outcome(), decided.listed())) {
      case Either.Left<BroadcastEnd, ProtocolViolation> decision -> {
        for (BranchResult frame : decided.listed()) {
          if (received.stream().noneMatch(seen -> seen.getGroup().equals(frame.getGroup()))) {
            unyielded.add(frame);
          }
        }
        end(decision.value());
      }
      case Either.Right<BroadcastEnd, ProtocolViolation> violation ->
          end(violated(violation.value()));
    }
  }

  private void end(BroadcastEnd end) {
    ended = end;
    if (running != null) {
      running.close();
    }
  }

  private BroadcastEnd violated(ProtocolViolation violation) {
    return endedAs(Completion.failed(new Interruption.Protocol(violation)));
  }

  /** The call ended as {@code outcome} without a decision, with the branches received so far. */
  private BroadcastEnd endedAs(Completion outcome) {
    List<BranchEnd> branches = new ArrayList<>();
    for (BranchResult frame : received) {
      if (BranchEnd.of(frame) instanceof Either.Left<BranchEnd, ProtocolViolation> branch) {
        branches.add(branch.value());
      }
    }
    return new BroadcastEnd(outcome, branches);
  }

  /**
   * The call decided as {@code outcome} with the branches {@code listed}, if the frames of its
   * stream were among them. A final frame that lists no branch decides the call alone, and the
   * branches received are all it has.
   */
  static Either<BroadcastEnd, ProtocolViolation> decided(
      List<BranchResult> received, Completion outcome, List<BranchResult> listed) {
    List<BranchResult> carriedFrames = listed.isEmpty() ? received : listed;
    if (!listed.isEmpty()) {
      for (BranchResult frame : received) {
        Optional<BranchResult> entry =
            listed.stream()
                .filter(candidate -> candidate.getGroup().equals(frame.getGroup()))
                .findFirst();
        if (entry.isEmpty()) {
          return Either.right(ProtocolViolation.branchNotInFinal(frame.getGroup()));
        }
        if (!entry.get().equals(frame)) {
          return Either.right(ProtocolViolation.branchDiffersFromFinal(frame.getGroup()));
        }
      }
    }
    List<BranchEnd> branches = new ArrayList<>();
    for (BranchResult frame : carriedFrames) {
      switch (BranchEnd.of(frame)) {
        case Either.Left<BranchEnd, ProtocolViolation> branch -> branches.add(branch.value());
        case Either.Right<BranchEnd, ProtocolViolation> violation -> {
          return Either.right(violation.value());
        }
      }
    }
    return Either.left(new BroadcastEnd(outcome, branches));
  }
}
