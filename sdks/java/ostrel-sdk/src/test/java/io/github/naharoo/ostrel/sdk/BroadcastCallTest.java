package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;

import io.github.naharoo.ostrel.sdk.wire.BranchResult;
import java.time.Duration;
import java.time.Instant;
import java.util.List;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

/**
 * A Broadcast Ostrel accepted: its branches come as each ends, once however many streams carried
 * them, and the call is decided last with every branch it lists.
 */
class BroadcastCallTest {
  private static final Instant WALL = Instant.parse("2026-12-19T10:00:00Z");
  private static final String OP = "acme.orders.v1.Notices/Announce";
  private static final Wait REATTACH_BACKOFF = Wait.named("sdk-reattach-backoff");
  private static final RpcStatus CLOSED = new RpcStatus(RpcCode.OK, "", true, false);

  private final ManualTime clock = ManualTime.startingAt(WALL);
  private final ScriptedRpcs rpcs = new ScriptedRpcs();
  private final NumberedTokens source = new NumberedTokens();
  private final Calls calls =
      new Calls(
          new Gateway(
              rpcs,
              NumberedTokens.over(source, clock),
              Backoff.drawnBy(window -> window),
              clock.time(),
              Bounds.defaults()));

  private static Asking<Conversation> over(ScriptedConversation stream, long generation) {
    return ScriptedRpcs.answered(stream.conversation(new Generation(generation)), generation);
  }

  private static String text(Completion completion) {
    return new String(
        assertInstanceOf(Completion.Response.class, completion).payload(),
        java.nio.charset.StandardCharsets.UTF_8);
  }

  private BroadcastCall broadcast(ScriptedConversation stream) {
    rpcs.willInvoke(over(stream, 1));
    Started started =
        Background.await(
            Background.run(
                () -> calls.start(CallRequest.of(OP, new byte[] {1}), Following.BRANCHES)));
    return BroadcastCall.of(started);
  }

  private static Optional<BranchEnd> next(BroadcastCall call) {
    return Background.await(Background.run(() -> call.nextBranch(report -> {})));
  }

  private static BroadcastEnd collect(BroadcastCall call) {
    return Background.await(Background.run(() -> call.collect(report -> {})));
  }

  private static Failure failureOf(BroadcastEnd end) {
    return assertInstanceOf(Completion.Failed.class, end.outcome()).failure();
  }

  private static Optional<Interruption> interruptionOf(BroadcastEnd end) {
    return failureOf(end).interruption();
  }

  private static Optional<Interruption> violation(ProtocolViolation violation) {
    return Optional.of(new Interruption.Protocol(violation));
  }

  @Test
  void aBroadcastIsStartedFollowingItsBranchesAndTheBranchesComeAsEachEnds() {
    ScriptedConversation stream =
        ScriptedConversation.open()
            .push(Frames.accepted(), Frames.branch("east", "e"), Frames.branch("west", "w"));
    BroadcastCall call = broadcast(stream);

    BranchEnd first = next(call).orElseThrow();
    BranchEnd second = next(call).orElseThrow();

    assertEquals(Following.BRANCHES, rpcs.invokes().get(0).following());
    assertEquals(Optional.of(CallId.parse(Frames.CALL)), call.callId());
    assertEquals("east", first.group());
    assertEquals("e", text(first.completion()));
    assertEquals("west", second.group());
    assertEquals("w", text(second.completion()));
  }

  @Test
  void theDecisionEndsTheBranchesAndListsEveryOneOfThemInTheOrderOfTheDispatch() {
    ScriptedConversation stream =
        ScriptedConversation.open()
            .push(
                Frames.accepted(),
                Frames.branch("west", "w"),
                Frames.decided(
                    "all",
                    Frames.wireBranch("east", "e"),
                    Frames.wireBranch("west", "w"),
                    Frames.wireBranch("north", "n")));
    BroadcastCall call = broadcast(stream);

    assertEquals("west", next(call).orElseThrow().group());
    assertEquals("east", next(call).orElseThrow().group());
    assertEquals("north", next(call).orElseThrow().group());
    assertEquals(Optional.empty(), next(call));
    BroadcastEnd end = collect(call);

    assertEquals("all", text(end.outcome()));
    assertEquals(
        List.of("east", "west", "north"), end.branches().stream().map(BranchEnd::group).toList());
  }

  @Test
  void aDecisionThatListsNoBranchDecidesTheCallAloneAndKeepsTheBranchesReceived() {
    ScriptedConversation stream =
        ScriptedConversation.open()
            .push(Frames.accepted(), Frames.branch("east", "e"), Frames.ok("all"));
    BroadcastCall call = broadcast(stream);

    BroadcastEnd end = collect(call);

    assertEquals("all", text(end.outcome()));
    assertEquals(List.of("east"), end.branches().stream().map(BranchEnd::group).toList());
  }

  @Test
  void aBroadcastThatFailedAsAWholeKeepsEveryBranchTheDecisionListsAndItsFailure() {
    ScriptedConversation stream =
        ScriptedConversation.open()
            .push(
                Frames.accepted(),
                Frames.decided(
                    io.github.naharoo.ostrel.sdk.wire.OutcomeCode.RESPONDER_FAILED,
                    io.github.naharoo.ostrel.sdk.wire.Executed.YES,
                    Frames.wireBranch("east", "e"),
                    Frames.wireBranch("west", "w")));
    BroadcastCall call = broadcast(stream);

    BroadcastEnd end = collect(call);

    assertEquals(OutcomeCode.RESPONDER_FAILED, failureOf(end).code());
    assertEquals(Executed.YES, failureOf(end).executed());
    assertEquals(List.of("east", "west"), end.branches().stream().map(BranchEnd::group).toList());
  }

  @Test
  void aBranchThatFailedIsABranchWhoseCompletionIsTheFailure() {
    ScriptedConversation stream =
        ScriptedConversation.open()
            .push(
                Frames.accepted(),
                Frames.branchFailed(
                    "east", io.github.naharoo.ostrel.sdk.wire.OutcomeCode.DEADLINE_EXCEEDED));
    BroadcastCall call = broadcast(stream);

    BranchEnd branch = next(call).orElseThrow();

    assertEquals(
        OutcomeCode.DEADLINE_EXCEEDED,
        assertInstanceOf(Completion.Failed.class, branch.completion()).failure().code());
  }

  @Test
  void aBranchWithNoOutcomeBreaksTheProtocolNamingItsGroup() {
    ScriptedConversation stream =
        ScriptedConversation.open()
            .push(
                Frames.accepted(),
                Frames.branchFrame(BranchResult.newBuilder().setGroup("east").build()));
    BroadcastCall call = broadcast(stream);

    BroadcastEnd end = collect(call);

    assertEquals(violation(ProtocolViolation.branchWithoutOutcome("east")), interruptionOf(end));
    assertEquals(
        "the branch `east` of the call carries no outcome",
        ProtocolViolation.branchWithoutOutcome("east").message());
  }

  @Test
  void aBranchTwiceOnOneStreamBreaksTheProtocolAndKeepsWhatWasReceived() {
    ScriptedConversation stream =
        ScriptedConversation.open()
            .push(
                Frames.accepted(),
                Frames.branch("east", "e"),
                Frames.branch("west", "w"),
                Frames.branch("east", "e"));
    BroadcastCall call = broadcast(stream);

    BroadcastEnd end = collect(call);

    assertEquals(violation(ProtocolViolation.branchRepeated("east")), interruptionOf(end));
    assertEquals(List.of("east", "west"), end.branches().stream().map(BranchEnd::group).toList());
    assertEquals(
        "one stream of the call carried the branch `east` twice",
        ProtocolViolation.branchRepeated("east").message());
  }

  @Test
  void aBranchTheDecisionDoesNotListBreaksTheProtocol() {
    ScriptedConversation stream =
        ScriptedConversation.open()
            .push(
                Frames.accepted(),
                Frames.branch("east", "e"),
                Frames.decided("all", Frames.wireBranch("west", "w")));
    BroadcastCall call = broadcast(stream);

    BroadcastEnd end = collect(call);

    assertEquals(violation(ProtocolViolation.branchNotInFinal("east")), interruptionOf(end));
    assertEquals(
        "the call's stream carried the branch `east`, which its final frame does not list",
        ProtocolViolation.branchNotInFinal("east").message());
  }

  @Test
  void aBranchTheDecisionListsWithAnotherResultBreaksTheProtocol() {
    ScriptedConversation stream =
        ScriptedConversation.open()
            .push(
                Frames.accepted(),
                Frames.branch("east", "e"),
                Frames.decided("all", Frames.wireBranch("east", "other")));
    BroadcastCall call = broadcast(stream);

    BroadcastEnd end = collect(call);

    assertEquals(violation(ProtocolViolation.branchDiffersFromFinal("east")), interruptionOf(end));
    assertEquals(
        "the call's final frame lists the branch `east` with another result than its frame",
        ProtocolViolation.branchDiffersFromFinal("east").message());
  }

  @Test
  void aListedBranchWithNoOutcomeBreaksTheProtocol() {
    ScriptedConversation stream =
        ScriptedConversation.open()
            .push(
                Frames.accepted(),
                Frames.decided("all", BranchResult.newBuilder().setGroup("east").build()));
    BroadcastCall call = broadcast(stream);

    BroadcastEnd end = collect(call);

    assertEquals(violation(ProtocolViolation.branchWithoutOutcome("east")), interruptionOf(end));
  }

  @Test
  void aBranchReAttachedStreamRepeatsIsYieldedOnceAndTheOthersAreTheNewOnes() {
    ScriptedConversation first =
        ScriptedConversation.open().push(Frames.accepted(), Frames.branch("east", "e"));
    ScriptedConversation second =
        ScriptedConversation.open()
            .push(
                Frames.accepted(),
                Frames.branch("east", "e"),
                Frames.branch("west", "w"),
                Frames.decided(
                    "all", Frames.wireBranch("east", "e"), Frames.wireBranch("west", "w")));
    rpcs.willAttach(over(second, 2));
    BroadcastCall call = broadcast(first);
    assertEquals("east", next(call).orElseThrow().group());

    first.end(CLOSED);
    CompletableFuture<Optional<BranchEnd>> waiting =
        Background.run(() -> call.nextBranch(report -> {}));
    clock.awaitPending(REATTACH_BACKOFF, Moment.afterStart(Duration.ofMillis(100)));
    clock.advance(Duration.ofMillis(100));

    assertEquals("west", Background.await(waiting).orElseThrow().group());
    assertEquals(Optional.empty(), next(call));
    assertEquals(Following.BRANCHES, rpcs.attaches().get(0).following());
    assertEquals(
        List.of("east", "west"), collect(call).branches().stream().map(BranchEnd::group).toList());
  }

  @Test
  void aBranchReAttachedStreamCarriesWithAnotherResultBreaksTheProtocol() {
    ScriptedConversation first =
        ScriptedConversation.open().push(Frames.accepted(), Frames.branch("east", "e"));
    ScriptedConversation second =
        ScriptedConversation.open().push(Frames.accepted(), Frames.branch("east", "changed"));
    rpcs.willAttach(over(second, 2));
    BroadcastCall call = broadcast(first);
    assertEquals("east", next(call).orElseThrow().group());

    first.end(CLOSED);
    CompletableFuture<BroadcastEnd> collecting = Background.run(() -> call.collect(report -> {}));
    clock.awaitPending(REATTACH_BACKOFF, Moment.afterStart(Duration.ofMillis(100)));
    clock.advance(Duration.ofMillis(100));

    BroadcastEnd end = Background.await(collecting);
    assertEquals(violation(ProtocolViolation.branchChanged("east")), interruptionOf(end));
    assertEquals(
        "a stream of the call carried the branch `east` with another result than before",
        ProtocolViolation.branchChanged("east").message());
    assertEquals(List.of("east"), end.branches().stream().map(BranchEnd::group).toList());
  }

  @Test
  void aBroadcastWhoseStreamsBreakUntilItsDeadlinePassesEndsWithTheBranchesItReceived() {
    ScriptedConversation first =
        ScriptedConversation.open().push(Frames.accepted(), Frames.branch("east", "e"));
    BroadcastCall call = broadcast(first);
    first.end(CLOSED);

    CompletableFuture<BroadcastEnd> collecting = Background.run(() -> call.collect(report -> {}));
    clock.awaitPending(REATTACH_BACKOFF, Moment.afterStart(Duration.ofMillis(100)));
    clock.advance(Duration.ofMinutes(6));

    BroadcastEnd end = Background.await(collecting);
    assertEquals(Optional.of(new Interruption.DeadlinePassed()), interruptionOf(end));
    assertEquals(List.of("east"), end.branches().stream().map(BranchEnd::group).toList());
  }

  @Test
  void aCallFollowedForItsResultThatIsSentABranchBreaksTheProtocol() {
    rpcs.willInvoke(
        over(ScriptedConversation.open().push(Frames.accepted(), Frames.branch("east", "e")), 1));
    Started.Running running =
        assertInstanceOf(
            Started.Running.class,
            Background.await(
                Background.run(
                    () -> calls.start(CallRequest.of(OP, new byte[] {1}), Following.RESULT))));

    Completion completion =
        Background.await(Background.run(() -> running.running().result(report -> {})));

    assertEquals(
        violation(ProtocolViolation.unexpectedFrame(ProtocolViolation.FrameKind.BRANCH)),
        assertInstanceOf(Completion.Failed.class, completion).failure().interruption());
  }

  // ------------------------------------------------------------------ attaching to a broadcast

  private BroadcastCall attached(ScriptedConversation stream) {
    rpcs.willAttach(over(stream, 1));
    Started started =
        Background.await(
            Background.run(() ->
                calls.attach(
                    CallId.parse(Frames.CALL),
                    Optional.empty(),
                    Optional.empty(),
                    Following.BRANCHES)));
    return BroadcastCall.of(started);
  }

  @Test
  void aBroadcastThatEndedAlreadyIsAttachedToWithItsBranchesAndItsDecision() {
    ScriptedConversation stream =
        ScriptedConversation.open()
            .push(
                Frames.branch("east", "e"),
                Frames.branch("west", "w"),
                Frames.decided(
                    "all", Frames.wireBranch("east", "e"), Frames.wireBranch("west", "w")));
    BroadcastCall call = attached(stream);

    assertEquals("east", next(call).orElseThrow().group());
    assertEquals("west", next(call).orElseThrow().group());
    assertEquals(Optional.empty(), next(call));
    assertEquals("all", text(collect(call).outcome()));
    assertEquals(Following.BRANCHES, rpcs.attaches().get(0).following());
  }

  @Test
  void aBroadcastThatEndedWithNoBranchListedIsAttachedToWithTheOnesItSent() {
    ScriptedConversation stream =
        ScriptedConversation.open().push(Frames.branch("east", "e"), Frames.ok("all"));
    BroadcastCall call = attached(stream);

    BroadcastEnd end = collect(call);

    assertEquals("all", text(end.outcome()));
    assertEquals(List.of("east"), end.branches().stream().map(BranchEnd::group).toList());
  }

  @Test
  void aBroadcastThatEndedWithNoBranchAtAllIsAttachedToWithItsOutcomeAlone() {
    ScriptedConversation stream = ScriptedConversation.open().push(Frames.ok("all"));
    BroadcastCall call = attached(stream);

    assertEquals(Optional.empty(), next(call));
    BroadcastEnd end = collect(call);

    assertEquals("all", text(end.outcome()));
    assertEquals(List.of(), end.branches());
  }

  @Test
  void aBroadcastThatFailedWithNoAcceptanceIsAttachedToWithTheFailure() {
    ScriptedConversation stream =
        ScriptedConversation.open()
            .push(
                Frames.failed(
                    io.github.naharoo.ostrel.sdk.wire.OutcomeCode.RESULT_EXPIRED,
                    io.github.naharoo.ostrel.sdk.wire.Executed.UNKNOWN));
    BroadcastCall call = attached(stream);

    BroadcastEnd end = collect(call);

    assertEquals(OutcomeCode.RESULT_EXPIRED, failureOf(end).code());
  }

  @Test
  void aBranchRepeatedBeforeAFinishedBroadcastWasDecidedBreaksTheProtocol() {
    ScriptedConversation stream =
        ScriptedConversation.open().push(Frames.branch("east", "e"), Frames.branch("east", "e"));

    BroadcastCall call = attached(stream);

    assertEquals(
        violation(ProtocolViolation.branchRepeated("east")), interruptionOf(collect(call)));
  }

  @Test
  void anAcceptedFrameAfterABranchOfAFinishedBroadcastBreaksTheProtocol() {
    ScriptedConversation stream =
        ScriptedConversation.open().push(Frames.branch("east", "e"), Frames.accepted());

    BroadcastCall call = attached(stream);

    assertEquals(violation(ProtocolViolation.acceptedAfterBranch()), interruptionOf(collect(call)));
    assertEquals(
        "the gateway accepted the call after it sent a branch of it",
        ProtocolViolation.acceptedAfterBranch().message());
  }

  @Test
  void aProgressFrameAfterABranchOfAFinishedBroadcastIsOneBeforeTheCallWasAccepted() {
    ScriptedConversation stream =
        ScriptedConversation.open().push(Frames.branch("east", "e"), Frames.progress(1, "p"));

    BroadcastCall call = attached(stream);

    assertEquals(
        violation(ProtocolViolation.beforeAccepted(ProtocolViolation.FrameKind.PROGRESS)),
        interruptionOf(collect(call)));
  }

  @Test
  void aBranchSentToAnAttachmentThatFollowsOnlyTheResultIsOneBeforeAcceptance() {
    rpcs.willAttach(over(ScriptedConversation.open().push(Frames.branch("east", "e")), 1));

    Started started =
        Background.await(
            Background.run(() ->
                calls.attach(
                    CallId.parse(Frames.CALL),
                    Optional.empty(),
                    Optional.empty(),
                    Following.RESULT)));

    Started.Finished finished = assertInstanceOf(Started.Finished.class, started);
    assertEquals(
        violation(ProtocolViolation.beforeAccepted(ProtocolViolation.FrameKind.BRANCH)),
        assertInstanceOf(Completion.Failed.class, finished.completion()).failure().interruption());
  }

  @Test
  void aBroadcastTheNodeRefusedBeforeAcceptingItFailsWithTheOutcomeItDecided() {
    rpcs.willInvoke(
        over(
            ScriptedConversation.open()
                .push(
                    Frames.failed(
                        io.github.naharoo.ostrel.sdk.wire.OutcomeCode.REJECTED,
                        io.github.naharoo.ostrel.sdk.wire.Executed.NO)),
            1));

    Started started =
        Background.await(
            Background.run(
                () -> calls.start(CallRequest.of(OP, new byte[] {1}), Following.BRANCHES)));

    Started.Finished finished = assertInstanceOf(Started.Finished.class, started);
    assertEquals(
        OutcomeCode.REJECTED,
        assertInstanceOf(Completion.Failed.class, finished.completion()).failure().code());
    assertFalse(started instanceof Started.Running);
  }
}
