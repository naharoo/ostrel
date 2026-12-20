package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.google.protobuf.StringValue;
import io.github.naharoo.ostrel.sdk.wire.BranchResult;
import io.github.naharoo.ostrel.sdk.wire.CallState;
import io.github.naharoo.ostrel.sdk.wire.CallStatus;
import io.github.naharoo.ostrel.sdk.wire.Outcome;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import java.util.function.Supplier;
import org.junit.jupiter.api.Test;

/** The branches of a Broadcast and how it ended, as a stub reads them. */
class BranchesTest {
  private static final String ID = "t.Svc/Announce";

  private final StreamingFixture fixture = new StreamingFixture();
  private final Ostrel ostrel = new Ostrel(fixture.calls, () -> {});

  private static Op<StringValue, StringValue, Oops> announce() {
    return Op.broadcast(ID, "h", "t", StringValue.parser(), StringValue.parser(), Oops::decode);
  }

  private static String wire(String value) {
    return new String(StringValue.of(value).toByteArray(), StandardCharsets.UTF_8);
  }

  private static <T> T read(Supplier<T> work) {
    return Background.await(Background.run(work));
  }

  private static BranchResult branch(String group, String value) {
    return Frames.wireBranch(group, wire(value));
  }

  private static List<String> groups(Branches<StringValue> branches) {
    return read(() -> {
      List<String> seen = new ArrayList<>();
      for (Optional<Branch<StringValue>> next = branches.next();
          next.isPresent();
          next = branches.next()) {
        seen.add(next.get().group() + "=" + next.get().response().getValue());
      }
      return seen;
    });
  }

  private Branches<StringValue> start(ScriptedConversation script) {
    fixture.rpcs.willInvoke(ScriptedRpcs.answered(script.conversation(new Generation(1)), 1));
    return ostrel.branches(announce(), StringValue.of("news"), CallOptions.none());
  }

  @Test
  void aBroadcastIsFollowedForItsBranchesAndYieldsEachOneDecodedAsItEnds() {
    ScriptedConversation script =
        ScriptedConversation.open()
            .push(
                Frames.accepted(),
                Frames.branch("east", wire("e")),
                Frames.branch("west", wire("w")),
                Frames.decided(wire("all"), branch("east", "e"), branch("west", "w")));

    Branches<StringValue> branches = start(script);

    assertEquals(List.of("east=e", "west=w"), groups(branches));
    assertEquals(Following.BRANCHES, fixture.rpcs.invokes().get(0).following());
    assertEquals(
        StringValue.of("news").toByteString(), fixture.rpcs.invokes().get(0).header().getPayload());
    assertEquals(CallId.parse(Frames.CALL), branches.callId());
  }

  @Test
  void aBranchThatFailedThrowsItsFailureFromResponse() {
    ScriptedConversation script =
        ScriptedConversation.open()
            .push(
                Frames.accepted(),
                Frames.branchFailed(
                    "east", io.github.naharoo.ostrel.sdk.wire.OutcomeCode.DEADLINE_EXCEEDED));
    Branches<StringValue> branches = start(script);

    Branch<StringValue> failed = read(branches::next).orElseThrow();
    CallException thrown = assertThrows(CallException.class, failed::response);

    assertEquals("east", failed.group());
    assertEquals(OutcomeCode.DEADLINE_EXCEEDED, thrown.code());
  }

  @Test
  void aBranchThatDoesNotDecodeIsAnInvalidResponseOfItsOwn() {
    ScriptedConversation script =
        ScriptedConversation.open().push(Frames.accepted(), Frames.branch("east", "ÿÿ"));
    Branches<StringValue> branches = start(script);

    Branch<StringValue> broken = read(branches::next).orElseThrow();
    CallException thrown = assertThrows(CallException.class, broken::response);

    assertEquals("INVALID_RESPONSE", thrown.detailCode());
    assertEquals(OutcomeCode.INTERNAL, thrown.code());
  }

  @Test
  void aBroadcastCollectedAnswersTheOutcomeAndEveryBranchTheDecisionLists() {
    ScriptedConversation script =
        ScriptedConversation.open()
            .push(
                Frames.accepted(),
                Frames.branch("west", wire("w")),
                Frames.decided(wire("all"), branch("east", "e"), branch("west", "w")));
    fixture.rpcs.willInvoke(ScriptedRpcs.answered(script.conversation(new Generation(1)), 1));

    Collected<StringValue> collected =
        read(() -> ostrel.collect(announce(), StringValue.of("news"), CallOptions.none()));

    assertEquals("all", collected.response().getValue());
    assertEquals(
        List.of("east", "west"), collected.branches().stream().map(Branch::group).toList());
    assertEquals("e", collected.branches().get(0).response().getValue());
    assertEquals(Following.BRANCHES, fixture.rpcs.invokes().get(0).following());
  }

  @Test
  void aCollectOfABroadcastThatFailedAsAWholeKeepsEveryBranchAndThrowsTheFailureFromResponse() {
    Outcome.Builder tooLarge =
        Outcome.newBuilder()
            .setCode(io.github.naharoo.ostrel.sdk.wire.OutcomeCode.RESPONDER_FAILED)
            .setExecuted(io.github.naharoo.ostrel.sdk.wire.Executed.YES)
            .setRejectReason(io.github.naharoo.ostrel.sdk.wire.RejectReason.PAYLOAD_TOO_LARGE);
    ScriptedConversation script =
        ScriptedConversation.open()
            .push(
                Frames.accepted(),
                Frames.decided(tooLarge, branch("east", "e"), branch("west", "w")));
    fixture.rpcs.willInvoke(ScriptedRpcs.answered(script.conversation(new Generation(1)), 1));

    Collected<StringValue> collected =
        read(() -> ostrel.collect(announce(), StringValue.of("news"), CallOptions.none()));
    CallException thrown = assertThrows(CallException.class, collected::response);

    assertEquals(OutcomeCode.RESPONDER_FAILED, thrown.code());
    assertEquals(RejectReason.PAYLOAD_TOO_LARGE, thrown.rejectReason());
    assertEquals(
        List.of("east", "west"), collected.branches().stream().map(Branch::group).toList());
  }

  @Test
  void aBroadcastTheNodeRefusedBeforeAcceptingItThrowsFromBranchesAndFailsACollect() {
    ScriptedConversation refused =
        ScriptedConversation.open()
            .push(
                Frames.failed(
                    io.github.naharoo.ostrel.sdk.wire.OutcomeCode.REJECTED,
                    io.github.naharoo.ostrel.sdk.wire.Executed.NO));
    fixture.rpcs.willInvoke(ScriptedRpcs.answered(refused.conversation(new Generation(1)), 1));
    CallException thrown =
        assertThrows(
            CallException.class,
            () -> ostrel.branches(announce(), StringValue.of("news"), CallOptions.none()));
    assertEquals(OutcomeCode.REJECTED, thrown.code());

    ScriptedConversation refusedAgain =
        ScriptedConversation.open()
            .push(
                Frames.failed(
                    io.github.naharoo.ostrel.sdk.wire.OutcomeCode.REJECTED,
                    io.github.naharoo.ostrel.sdk.wire.Executed.NO));
    fixture.rpcs.willInvoke(ScriptedRpcs.answered(refusedAgain.conversation(new Generation(2)), 2));
    Collected<StringValue> collected =
        ostrel.collect(announce(), StringValue.of("news"), CallOptions.none());

    assertEquals(List.of(), collected.branches());
    assertEquals(
        OutcomeCode.REJECTED, assertThrows(CallException.class, collected::response).code());
  }

  @Test
  void aBroadcastThatWasStartedElsewhereIsAttachedToWithItsBranchesSoFar() {
    fixture.rpcs.willAttach(
        ScriptedRpcs.answered(
            ScriptedConversation.open()
                .push(
                    Frames.branch("east", wire("e")),
                    Frames.decided(wire("all"), branch("east", "e")))
                .conversation(new Generation(1)),
            1));

    Branches<StringValue> branches = ostrel.attachBroadcast(announce(), CallId.parse(Frames.CALL));

    assertEquals(List.of("east=e"), groups(branches));
    assertEquals(Following.BRANCHES, fixture.rpcs.attaches().get(0).following());
    assertEquals(ID, fixture.rpcs.attaches().get(0).header().getExpectedOp());
    assertEquals("all", read(() -> branches.collect()).response().getValue());
  }

  @Test
  void aBranchesHandleIsCancelledByTheCancelRpcAndAnswersWhereTheCallStands() {
    ScriptedConversation script = ScriptedConversation.open().push(Frames.accepted());
    Branches<StringValue> branches = start(script);
    fixture.rpcs.willCancel(
        ScriptedRpcs.answered(
            CallStatus.newBuilder()
                .setCallId(Frames.CALL)
                .setOp(ID)
                .setState(CallState.RUNNING)
                .setCancelRequested(true)
                .build(),
            1));

    CallSnapshot snapshot = branches.cancel("stop");

    assertTrue(snapshot.cancelRequested());
    assertEquals("stop", fixture.rpcs.cancels().get(0).getReason());
    assertFalse(fixture.rpcs.cancels().isEmpty());
    assertInstanceOf(Branches.class, branches);
  }
}
