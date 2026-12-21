use ostrel_backend::types::{CallState, QueueGroup};
use ostrel_gateway_proto::identifiers::{CallId, OpId};

use super::*;
use crate::armed_loops::Answer;

const LAUNCH: &str = "launch-7";
const OTHER_LAUNCH: &str = "launch-8";

/// A directory of this test alone, removed when the test ends.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("ostrel-chaos-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&path).expect("the directory is made");
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).expect("the directory is removed");
    }
}

/// A probe of the node of `launch` that serves for as long as the returned value lives and records its port the
/// way a node on a manual clock does; what it is told to release is of no interest to the test that holds it.
fn with_a_probe(dir: &Dir, launch: &'static str) -> probe::Served {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port of its own");
    let served = probe::serve_releasing(
        &listener,
        launch,
        Arc::new(Answer::default),
        Arc::new(|| {}),
        Arc::new(|| {}),
    )
    .expect("the probe serves");
    ClockFile::at(dir.0.join(CLOCK_FILE_NAME))
        .write_probe_port(launch, served.port())
        .expect("the port is recorded");
    served
}

fn call_changed() -> Event {
    Event::CallChanged {
        call_id: CallId::generate(),
        state: CallState::Completed,
    }
}

fn enqueued() -> Event {
    Event::Enqueued {
        op: "acme.orders.v1.Orders/Create"
            .parse::<OpId>()
            .expect("an op id"),
        group: QueueGroup::Unassigned,
    }
}

#[test]
fn a_node_whose_arm_file_does_not_exist_delivers_everything_holds_nothing_and_says_nothing() {
    let dir = Dir::new();
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);

    assert!(node.delivers(&call_changed()));
    assert!(!node.holds("dispatch"));
    assert_eq!(
        Interventions::in_dir(dir.0.clone())
            .acknowledged(LAUNCH)
            .expect("nothing was said"),
        Vec::<String>::new()
    );
}

#[test]
fn an_armed_kind_is_dropped_and_acknowledged_and_another_kind_is_delivered() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    scenario
        .drop_notifications(LAUNCH, "CallChanged")
        .expect("armed");

    assert!(!node.delivers(&call_changed()));
    assert!(node.delivers(&enqueued()));
    assert_eq!(
        scenario.acknowledged(LAUNCH).expect("said"),
        ["dropped CallChanged"]
    );
}

#[test]
fn every_notification_of_an_armed_kind_is_dropped_and_each_is_acknowledged() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    scenario
        .drop_notifications(LAUNCH, "CallChanged")
        .expect("armed");

    assert!(!node.delivers(&call_changed()));
    assert!(!node.delivers(&call_changed()));
    assert_eq!(
        scenario.acknowledged(LAUNCH).expect("said"),
        ["dropped CallChanged", "dropped CallChanged"]
    );
}

#[test]
fn a_held_method_is_held_and_acknowledged_and_another_method_is_not() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    scenario.hold(LAUNCH, "dispatch").expect("armed");

    assert!(node.holds("dispatch"));
    assert!(!node.holds("admit"));
    assert_eq!(
        scenario.acknowledged(LAUNCH).expect("said"),
        ["held dispatch"]
    );
}

#[test]
fn the_claims_of_one_kind_are_held_and_acknowledged_with_their_entries_by_the_node_that_was_armed_for_them()
 {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    scenario
        .hold_claims(LAUNCH, ExpiryKind::AttemptLease)
        .expect("armed");

    assert!(node.holds_claims(ExpiryKind::AttemptLease));
    assert!(
        !node.holds_claims(ExpiryKind::Progress),
        "the gate names the kind"
    );
    assert!(!node.holds("dispatch"));
    node.lost_claim(ExpiryKind::AttemptLease, 3);
    assert_eq!(
        scenario.acknowledged(LAUNCH).expect("said"),
        ["held claim_expired:AttemptLease 3"]
    );
}

#[test]
fn a_gate_that_is_opened_holds_no_reaper_claim_any_more() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    scenario
        .hold_claims(LAUNCH, ExpiryKind::AttemptLease)
        .expect("armed");
    assert!(node.holds_claims(ExpiryKind::AttemptLease));

    scenario.disarm(LAUNCH).expect("the gate opens");

    assert!(!node.holds_claims(ExpiryKind::AttemptLease));
}

#[test]
fn any_method_of_the_backend_can_be_held_and_no_other_method_with_it() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    scenario.hold(LAUNCH, "admit").expect("armed");

    assert!(node.holds("admit"));
    assert!(!node.holds("dispatch"));
    assert_eq!(scenario.acknowledged(LAUNCH).expect("said"), ["held admit"]);
}

#[test]
fn a_method_the_backend_does_not_have_is_refused_loudly_and_arms_nothing() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());

    let refused = scenario
        .hold(LAUNCH, "frobnicate")
        .expect_err("a hold the node would never apply is refused");

    assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(
        refused.to_string(),
        "the Backend has no method `frobnicate`, so the node can hold no call of it"
    );
    assert!(!FileInterference::of_launch(dir.0.clone(), LAUNCH).holds("frobnicate"));
}

#[test]
fn a_hold_of_the_next_call_holds_the_first_call_of_the_method_and_lets_every_later_call_pass() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    std::fs::write(arm_file(&dir.0, LAUNCH), "hold-next admit 1\n").expect("armed");

    assert!(!node.holds("dispatch"), "another method is not held");
    assert!(node.holds("admit"), "the first call is held");
    assert!(!node.holds("admit"), "the second call passes");
    assert!(!node.holds("admit"), "the third call passes");
    assert_eq!(
        scenario.acknowledged(LAUNCH).expect("said"),
        ["held admit 1"]
    );
}

#[test]
fn a_scenario_arms_a_hold_of_the_next_call_once_for_each_call_and_is_refused_a_method_the_backend_does_not_have()
 {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    scenario.hold_next(LAUNCH, "call").expect("armed");
    scenario.hold_next(LAUNCH, "call").expect("armed again");

    let refused = scenario
        .hold_next(LAUNCH, "frobnicate")
        .expect_err("refused");

    assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(
        std::fs::read_to_string(arm_file(&dir.0, LAUNCH)).expect("the arm file"),
        "hold-next call 1\nhold-next call 2\n"
    );
    assert!(node.holds("call"));
    assert!(node.holds("call"));
    assert!(!node.holds("call"));
}

#[test]
fn a_hold_of_the_next_call_armed_again_after_a_disarm_holds_the_next_call_and_says_so_under_its_own_number()
 {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    scenario.hold_next(LAUNCH, "admit").expect("armed");
    assert!(node.holds("admit"), "the first arming holds its call");
    scenario.disarm(LAUNCH).expect("disarmed");
    scenario.hold_next(LAUNCH, "admit").expect("armed again");

    assert!(node.holds("admit"), "the second arming holds its call");
    assert!(!node.holds("admit"), "the call after it passes");
    assert_eq!(
        scenario.acknowledged(LAUNCH).expect("said"),
        ["held admit 1", "held admit 2"]
    );
}

#[test]
fn a_hold_of_the_next_call_names_the_line_the_node_says_when_it_holds_it() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());

    let first = scenario.hold_next(LAUNCH, "admit").expect("armed");
    scenario.disarm(LAUNCH).expect("disarmed");
    let second = scenario.hold_next(LAUNCH, "admit").expect("armed again");

    assert_eq!(
        (first.as_str(), second.as_str()),
        ("held admit 1", "held admit 2")
    );
}

#[test]
fn two_holds_of_the_next_call_hold_the_first_two_calls() {
    let dir = Dir::new();
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    std::fs::write(
        arm_file(&dir.0, LAUNCH),
        "hold-next admit 1\nhold-next admit 2\n",
    )
    .expect("armed");

    assert!(node.holds("admit"));
    assert!(node.holds("admit"));
    assert!(!node.holds("admit"));
}

#[test]
fn a_hold_of_the_next_call_is_not_used_up_by_a_standing_hold_of_another_method() {
    let dir = Dir::new();
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    std::fs::write(
        arm_file(&dir.0, LAUNCH),
        "hold dispatch\nhold-next admit 1\n",
    )
    .expect("armed");

    assert!(node.holds("dispatch"));
    assert!(node.holds("dispatch"));
    assert!(node.holds("admit"));
    assert!(!node.holds("admit"));
}

#[test]
fn a_hold_does_not_drop_and_a_drop_does_not_hold() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    scenario.hold(LAUNCH, "dispatch").expect("armed");
    scenario
        .drop_notifications(LAUNCH, "Enqueued")
        .expect("armed");

    assert!(node.delivers(&call_changed()));
    assert!(!node.holds("Enqueued"));
    assert!(!node.delivers(&enqueued()));
    assert!(node.holds("dispatch"));
}

#[test]
fn the_arm_file_of_another_launch_does_not_touch_this_node() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    scenario
        .drop_notifications(OTHER_LAUNCH, "CallChanged")
        .expect("armed");
    scenario.hold(OTHER_LAUNCH, "dispatch").expect("armed");
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);

    assert!(node.delivers(&call_changed()));
    assert!(!node.holds("dispatch"));
    assert_eq!(
        scenario.acknowledged(LAUNCH).expect("said"),
        Vec::<String>::new()
    );
}

#[test]
fn a_disarmed_node_delivers_again_and_disarming_a_node_never_armed_is_not_an_error() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    scenario
        .drop_notifications(LAUNCH, "CallChanged")
        .expect("armed");
    assert!(!node.delivers(&call_changed()));

    scenario.disarm(LAUNCH).expect("disarmed");
    scenario
        .disarm(OTHER_LAUNCH)
        .expect("a node never armed is disarmed");

    assert!(node.delivers(&call_changed()));
}

#[test]
#[should_panic(expected = "the chaos arm file holds `explode CallChanged`, which is no directive")]
fn an_arm_file_with_an_unknown_directive_is_refused_loudly() {
    let dir = Dir::new();
    std::fs::write(arm_file(&dir.0, LAUNCH), "explode CallChanged\n").expect("written");

    FileInterference::of_launch(dir.0.clone(), LAUNCH).delivers(&call_changed());
}

#[test]
#[should_panic(expected = "the chaos arm file holds `drop`, which is no directive")]
fn an_arm_file_with_a_directive_that_names_nothing_is_refused_loudly() {
    let dir = Dir::new();
    std::fs::write(arm_file(&dir.0, LAUNCH), "drop\n").expect("written");

    FileInterference::of_launch(dir.0.clone(), LAUNCH).delivers(&call_changed());
}

#[test]
fn every_kind_of_event_has_its_own_name() {
    let names = [
        kind_of(&Event::ContractsChanged {
            seq: ostrel_backend::types::Seq::default(),
        }),
        kind_of(&Event::MembershipChanged {
            op: "acme.orders.v1.Orders/Create".parse().expect("an op id"),
        }),
        kind_of(&enqueued()),
        kind_of(&call_changed()),
    ];

    assert_eq!(
        names,
        [
            "ContractsChanged",
            "MembershipChanged",
            "Enqueued",
            "CallChanged"
        ]
    );
}

#[tokio::test]
async fn a_scenario_waits_until_the_node_has_said_what_it_did() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    scenario
        .drop_notifications(LAUNCH, "CallChanged")
        .expect("armed");
    assert!(!node.delivers(&call_changed()));

    scenario
        .until_acknowledged(LAUNCH, "dropped CallChanged")
        .await
        .expect("the node said it");
}

#[tokio::test(start_paused = true)]
async fn a_scenario_that_the_node_never_answers_is_told_what_it_waited_for() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());

    let stalled = scenario
        .until_acknowledged(LAUNCH, "dropped CallChanged")
        .await
        .expect_err("the node said nothing");

    assert!(
        stalled
            .to_string()
            .contains("the node saying what it interfered with"),
        "{stalled}"
    );
}

#[test]
fn a_directive_whose_line_is_not_ended_yet_is_not_armed() {
    let dir = Dir::new();
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    std::fs::write(arm_file(&dir.0, LAUNCH), "hold dispatch").expect("a partial line is written");

    assert!(!node.holds("dispatch"));

    std::fs::write(arm_file(&dir.0, LAUNCH), "hold dispatch\n").expect("the line is ended");
    assert!(node.holds("dispatch"));
}

#[test]
fn arming_leaves_every_directive_in_the_arm_file_and_no_other_file() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    scenario.hold(LAUNCH, "dispatch").expect("armed");
    scenario
        .drop_notifications(LAUNCH, "CallChanged")
        .expect("armed");

    assert_eq!(
        std::fs::read_to_string(arm_file(&dir.0, LAUNCH)).expect("the arm file"),
        "hold dispatch\ndrop CallChanged\n"
    );
    let mut files: Vec<_> = std::fs::read_dir(&dir.0)
        .expect("the directory")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    files.sort();
    assert_eq!(files, [std::ffi::OsString::from("chaos-launch-7.arm")]);
}

#[test]
fn a_node_told_a_directory_and_no_launch_token_is_refused_and_one_told_no_directory_is_not_decorated()
 {
    let dir = Dir::new();
    let directory = Some(dir.0.clone().into_os_string());

    assert!(decorator_of(directory.clone(), None).is_err());
    assert!(decorator_of(directory.clone(), Some(String::new())).is_err());
    assert!(decorator_of(directory, Some(LAUNCH.to_owned())).is_ok());
    assert!(decorator_of(None, None).is_ok());
}

fn cancel_of(call_id: CallId) -> Event {
    Event::CancelAttempt {
        attempt: ostrel_gateway_proto::identifiers::AttemptRef {
            call_id,
            branch: ostrel_gateway_proto::identifiers::Branch::Unicast,
            attempt: ostrel_gateway_proto::identifiers::AttemptNumber::FIRST,
        },
        reason: "no longer wanted".to_owned(),
    }
}

#[test]
fn a_node_holds_the_delivery_of_notifications_only_once_the_scenario_armed_it_and_says_so() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    assert!(!node.holds_delivery());

    scenario
        .hold_delivery(LAUNCH)
        .expect("the directive is armed");
    node.held_delivery();

    assert!(node.holds_delivery());
    assert_eq!(
        scenario.acknowledged(LAUNCH).expect("the node said"),
        vec!["held notifications".to_owned()]
    );
}

#[test]
fn a_node_holds_the_delivery_of_calls_only_once_the_scenario_armed_it_and_says_so() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    assert!(!node.holds_delivery_of_calls());

    scenario
        .hold_delivery_of_calls(LAUNCH)
        .expect("the directive is armed");
    node.held_delivery_of_calls();

    assert!(node.holds_delivery_of_calls());
    assert!(!node.holds_delivery());
    assert_eq!(
        scenario.acknowledged(LAUNCH).expect("the node said"),
        vec!["held call-notifications".to_owned()]
    );
}

#[test]
fn holding_the_delivery_of_node_channels_holds_no_delivery_of_calls() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);

    scenario
        .hold_delivery(LAUNCH)
        .expect("the directive is armed");

    assert!(!node.holds_delivery_of_calls());
}

#[test]
fn holding_the_delivery_of_calls_of_one_node_holds_no_other_nodes() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let other = FileInterference::of_launch(dir.0.clone(), OTHER_LAUNCH);

    scenario
        .hold_delivery_of_calls(LAUNCH)
        .expect("the directive is armed");

    assert!(!other.holds_delivery_of_calls());
}

#[test]
fn holding_the_delivery_of_one_node_holds_no_other_nodes() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let other = FileInterference::of_launch(dir.0.clone(), OTHER_LAUNCH);

    scenario
        .hold_delivery(LAUNCH)
        .expect("the directive is armed");

    assert!(!other.holds_delivery());
}

#[test]
fn a_reported_kind_names_the_call_of_each_notification_a_subscriber_is_given() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    let (first, second) = (CallId::generate(), CallId::generate());
    scenario
        .report_cancels(LAUNCH)
        .expect("the directive is armed");

    node.reached(&cancel_of(first));
    node.reached(&call_changed());
    node.reached(&cancel_of(second));

    assert_eq!(
        scenario.acknowledged(LAUNCH).expect("the node said"),
        vec![
            format!("reached CancelAttempt {first}"),
            format!("reached CancelAttempt {second}")
        ]
    );
}

#[test]
fn a_kind_that_is_not_reported_says_nothing_when_a_subscriber_is_given_it() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);

    node.reached(&cancel_of(CallId::generate()));

    assert_eq!(
        scenario.acknowledged(LAUNCH).expect("nothing was said"),
        Vec::<String>::new()
    );
}

#[test]
fn releasing_the_delivery_ends_that_hold_alone_and_keeps_every_other_directive() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    scenario.hold_delivery(LAUNCH).expect("armed");
    scenario.report_cancels(LAUNCH).expect("armed");
    scenario.hold(LAUNCH, "dispatch").expect("armed");

    scenario
        .release_delivery(LAUNCH)
        .expect("the delivery is released");

    assert!(!node.holds_delivery());
    assert!(node.holds("dispatch"));
    node.reached(&cancel_of(CallId::generate()));
    assert_eq!(
        scenario
            .acknowledged(LAUNCH)
            .expect("the node said")
            .iter()
            .filter(|line| line.starts_with("reached CancelAttempt "))
            .count(),
        1
    );
}

#[test]
fn a_reported_change_of_the_contracts_names_its_sequence_when_a_subscriber_is_given_it() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    scenario
        .report_contracts_changed(LAUNCH)
        .expect("the directive is armed");

    node.reached(&Event::ContractsChanged {
        seq: ostrel_backend::types::Seq::from(41),
    });
    node.reached(&call_changed());

    assert_eq!(
        scenario.acknowledged(LAUNCH).expect("the node said"),
        vec!["reached ContractsChanged 41".to_owned()]
    );
}

#[test]
fn a_reported_enqueue_is_said_once_for_each_notification_of_a_queue_a_subscriber_is_given() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    let enqueued = || Event::Enqueued {
        op: "shop.v1.Orders/Create".parse::<OpId>().expect("an op"),
        group: QueueGroup::Unassigned,
    };

    node.reached(&enqueued());
    assert_eq!(
        scenario.acknowledged(LAUNCH).expect("the node said"),
        Vec::<String>::new(),
        "nothing is said before the directive is armed"
    );
    scenario.report_enqueued(LAUNCH).expect("armed");
    node.reached(&enqueued());
    node.reached(&call_changed());
    node.reached(&enqueued());

    assert_eq!(
        scenario.acknowledged(LAUNCH).expect("the node said"),
        vec!["reached Enqueued".to_owned(); 2]
    );
}

#[tokio::test(start_paused = true)]
async fn a_scenario_waits_for_a_line_to_be_said_as_many_times_as_it_asks_and_no_fewer() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    scenario
        .drop_notifications(LAUNCH, "CallChanged")
        .expect("armed");
    assert!(!node.delivers(&call_changed()));

    let stalled = scenario
        .until_acknowledged_times(LAUNCH, "dropped CallChanged", 2)
        .await
        .expect_err("the node said it once");
    assert!(
        stalled.to_string().contains("dropped CallChanged"),
        "{stalled}"
    );
    assert!(!node.delivers(&call_changed()));

    scenario
        .until_acknowledged_times(LAUNCH, "dropped CallChanged", 2)
        .await
        .expect("the node said it twice");
}

/// Records each `write` call it gets, as a file does, so that a test sees how a line reaches it.
#[derive(Default)]
struct Calls(Vec<Vec<u8>>);

impl Write for Calls {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.push(bytes.to_vec());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn an_acknowledgement_reaches_the_ack_file_as_one_write_of_the_whole_line() {
    let dir = Dir::new();
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    let mut file = Calls::default();

    node.say(&mut file, "dropped", "CallChanged")
        .expect("the line is written");

    assert_eq!(file.0, vec![b"dropped CallChanged\n".to_vec()]);
}

/// A file that takes at most `limit` bytes of a write, as a full pipe or a signal can make one do.
struct Short {
    limit: usize,
    taken: Vec<u8>,
}

impl Write for Short {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let taken = bytes.len().min(self.limit);
        self.taken.extend_from_slice(&bytes[..taken]);
        Ok(taken)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn an_acknowledgement_a_short_write_cut_is_still_written_whole() {
    let dir = Dir::new();
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    let mut file = Short {
        limit: 3,
        taken: Vec::new(),
    };

    node.say(&mut file, "held", "dispatch")
        .expect("the line is written");

    assert_eq!(file.taken, b"held dispatch\n".to_vec());
}

#[tokio::test(start_paused = true)]
async fn a_stall_of_a_wait_for_the_node_to_say_something_shows_what_the_ack_file_held() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    for number in 0..25 {
        node.acknowledge("held", &format!("claim {number}"));
    }

    let stalled = scenario
        .until_acknowledged(LAUNCH, "dropped CallChanged")
        .await
        .expect_err("the node never said it");

    let shown = stalled.to_string();
    assert!(shown.contains("held claim 24"), "{shown}");
    assert!(
        shown.contains("held claim 5\n") || shown.ends_with("held claim 5"),
        "{shown}"
    );
    assert!(!shown.contains("held claim 4\n"), "{shown}");
    assert!(shown.contains("(5 earlier lines left out)"), "{shown}");
}

#[test]
fn a_pause_of_the_next_call_names_its_line_and_is_refused_a_method_the_backend_does_not_have() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let _probe = with_a_probe(&dir, LAUNCH);

    let line = scenario.pause_next(LAUNCH, "wait").expect("armed");
    let refused = scenario
        .pause_next(LAUNCH, "frobnicate")
        .expect_err("refused");

    assert_eq!(line, "paused wait 1");
    assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(
        std::fs::read_to_string(arm_file(&dir.0, LAUNCH)).expect("the arm file"),
        "pause-next wait 1\n"
    );
}

#[test]
fn a_pause_of_the_answer_of_a_claim_is_armed_by_its_own_name_and_no_other_directive_takes_that_name()
 {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let _probe = with_a_probe(&dir, LAUNCH);
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);

    let line = scenario
        .pause_next(LAUNCH, CLAIM_ANSWER)
        .expect("a pause of the answer of a claim is armed");
    let failed = scenario
        .fail_next(LAUNCH, CLAIM_ANSWER)
        .expect_err("an answer cannot be failed");
    let held = scenario
        .hold_next(LAUNCH, CLAIM_ANSWER)
        .expect_err("an answer cannot be held for good");

    assert_eq!(line, format!("paused {CLAIM_ANSWER} 1"));
    assert_eq!(failed.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(held.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(
        node.pauses("claim_invocations"),
        None,
        "the claim itself is not paused, only its answer"
    );
    assert_eq!(node.pauses(CLAIM_ANSWER), Some(format!("{CLAIM_ANSWER} 1")));
}

#[test]
fn a_pause_of_the_next_call_pauses_one_call_of_its_method_says_so_and_ends_when_released() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let _probe = with_a_probe(&dir, LAUNCH);
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    scenario.pause_next(LAUNCH, "wait").expect("armed");

    assert_eq!(
        node.pauses("dispatch"),
        None,
        "another method is not paused"
    );
    assert_eq!(node.pauses("wait"), Some("wait 1".to_owned()));
    assert_eq!(node.pauses("wait"), None, "the call after it passes");
    assert!(node.still_paused("wait 1"));
    assert!(!node.holds("wait"), "a pause is no hold");
    scenario.release_pauses(LAUNCH).expect("released");

    assert!(!node.still_paused("wait 1"));
    assert_eq!(
        scenario.acknowledged(LAUNCH).expect("said"),
        ["paused wait 1"]
    );
}

#[test]
fn releasing_the_pauses_leaves_every_other_directive_and_a_node_without_an_arm_file_has_none_to_release()
 {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let _probe = with_a_probe(&dir, LAUNCH);
    scenario
        .release_pauses(LAUNCH)
        .expect("nothing to release is no failure");
    scenario.hold_next(LAUNCH, "admit").expect("armed");
    scenario.pause_next(LAUNCH, "wait").expect("armed");
    scenario
        .drop_notifications(LAUNCH, "CallChanged")
        .expect("armed");

    scenario.release_pauses(LAUNCH).expect("released");

    assert_eq!(
        std::fs::read_to_string(arm_file(&dir.0, LAUNCH)).expect("the arm file"),
        "hold-next admit 1\ndrop CallChanged\n"
    );
}

#[test]
fn the_pauses_of_one_node_are_not_the_pauses_of_another() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let _probe = with_a_probe(&dir, LAUNCH);
    let other = FileInterference::of_launch(dir.0.clone(), OTHER_LAUNCH);
    scenario.pause_next(LAUNCH, "wait").expect("armed");

    assert_eq!(other.pauses("wait"), None);
}

#[test]
fn a_failure_of_the_next_call_fails_the_first_call_of_the_method_and_lets_every_later_call_pass() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    std::fs::write(arm_file(&dir.0, LAUNCH), "fail-next grant 1\n").expect("armed");

    assert!(!node.fails("append"), "another method is not failed");
    assert!(node.fails("grant"), "the first call is failed");
    assert!(!node.fails("grant"), "the second call passes");
    assert!(!node.fails("grant"), "the third call passes");
    assert_eq!(
        scenario.acknowledged(LAUNCH).expect("said"),
        ["failed grant 1"]
    );
}

#[test]
fn a_scenario_arms_a_failure_of_the_next_call_once_for_each_call_and_is_refused_a_method_the_backend_does_not_have()
 {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);

    let first = scenario.fail_next(LAUNCH, "grant").expect("armed");
    let second = scenario.fail_next(LAUNCH, "grant").expect("armed again");
    let refused = scenario
        .fail_next(LAUNCH, "frobnicate")
        .expect_err("no such method");

    assert_eq!(
        (first.as_str(), second.as_str()),
        ("failed grant 1", "failed grant 2")
    );
    assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput);
    assert!(node.fails("grant"));
    assert!(node.fails("grant"));
    assert!(!node.fails("grant"), "two armings fail two calls");
    assert_eq!(
        scenario.acknowledged(LAUNCH).expect("said"),
        ["failed grant 1", "failed grant 2"]
    );
}

#[test]
fn a_failure_of_the_next_call_and_a_hold_of_the_next_call_of_one_method_each_take_a_call_of_their_own()
 {
    let dir = Dir::new();
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    std::fs::write(
        arm_file(&dir.0, LAUNCH),
        "hold-next grant 1\nfail-next grant 2\n",
    )
    .expect("armed");

    assert!(node.holds("grant"), "the hold takes the first call");
    assert!(!node.holds("grant"), "the hold is spent");
    assert!(node.fails("grant"), "the failure is not spent by the hold");
    assert!(!node.fails("grant"), "the failure is spent");
}

#[test]
fn releasing_the_pauses_tells_the_probe_of_the_launch_and_no_other_probe() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let file = ClockFile::at(dir.0.join(CLOCK_FILE_NAME));
    let told = |launch: &'static str| {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port of its own");
        let released = Arc::new(AtomicU64::new(0));
        let probe = probe::serve_releasing(
            &listener,
            launch,
            Arc::new(Answer::default),
            Arc::new(|| {}),
            {
                let released = Arc::clone(&released);
                Arc::new(move || {
                    released.fetch_add(1, Ordering::SeqCst);
                })
            },
        )
        .expect("the probe serves");
        file.write_probe_port(launch, probe.port())
            .expect("the port is recorded");
        (probe, released)
    };
    let (_probe, released) = told(LAUNCH);
    let (_other_probe, other_released) = told(OTHER_LAUNCH);
    scenario.pause_next(LAUNCH, "wait").expect("armed");

    scenario.release_pauses(LAUNCH).expect("released");

    assert_eq!(
        (
            released.load(Ordering::SeqCst),
            other_released.load(Ordering::SeqCst)
        ),
        (1, 0)
    );
}

#[test]
fn releasing_one_pause_ends_that_pause_alone_and_the_call_that_follows_it_is_paused_by_the_next_one()
 {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let _probe = with_a_probe(&dir, LAUNCH);
    let node = FileInterference::of_launch(dir.0.clone(), LAUNCH);
    let first = scenario.pause_next(LAUNCH, "cancel").expect("armed");
    let second = scenario.pause_next(LAUNCH, "cancel").expect("armed");
    assert_eq!(node.pauses("cancel"), Some("cancel 1".to_owned()));

    scenario.release_pause(LAUNCH, &first).expect("released");

    assert!(!node.still_paused("cancel 1"), "the first pause ended");
    assert!(node.still_paused("cancel 2"), "the second still holds");
    assert_eq!(node.pauses("cancel"), Some("cancel 2".to_owned()));
    assert_eq!(second, "paused cancel 2");
    assert_eq!(
        std::fs::read_to_string(arm_file(&dir.0, LAUNCH)).expect("the arm file"),
        "pause-next cancel 2\n"
    );
}

#[test]
fn releasing_a_pause_that_was_never_armed_changes_nothing_and_a_line_that_names_no_pause_is_refused()
 {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let _probe = with_a_probe(&dir, LAUNCH);
    scenario.pause_next(LAUNCH, "cancel").expect("armed");

    scenario
        .release_pause(LAUNCH, "paused cancel 9")
        .expect("a pause that is not armed has nothing to release");
    let refused = scenario
        .release_pause(LAUNCH, "held cancel 1")
        .expect_err("a hold is no pause");

    assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(
        std::fs::read_to_string(arm_file(&dir.0, LAUNCH)).expect("the arm file"),
        "pause-next cancel 1\n"
    );
}

#[test]
fn a_pause_on_a_node_without_a_probe_is_refused_because_nothing_could_release_it() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());

    let refused = scenario
        .pause_next(LAUNCH, "wait")
        .expect_err("a call paused on a node with no probe would hold for ever");

    assert_eq!(refused.kind(), std::io::ErrorKind::Unsupported);
    assert!(
        refused.to_string().contains("has no probe"),
        "the refusal says why: {refused}"
    );
    assert!(
        !arm_file(&dir.0, LAUNCH).exists(),
        "a refused pause arms nothing"
    );
}

#[test]
fn releasing_a_pause_the_arm_file_holds_on_a_node_without_a_probe_fails_instead_of_reporting_a_release()
 {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    std::fs::write(arm_file(&dir.0, LAUNCH), "pause-next wait 1\n").expect("armed by hand");

    let refused = scenario
        .release_pauses(LAUNCH)
        .expect_err("nothing can wake the paused call");

    assert_eq!(refused.kind(), std::io::ErrorKind::Unsupported);
}

#[test]
fn disarming_a_node_that_holds_a_pause_tells_its_probe_so_that_the_paused_call_goes_on() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let released = Arc::new(AtomicU64::new(0));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port of its own");
    let probe = probe::serve_releasing(
        &listener,
        LAUNCH,
        Arc::new(Answer::default),
        Arc::new(|| {}),
        {
            let released = Arc::clone(&released);
            Arc::new(move || {
                released.fetch_add(1, Ordering::SeqCst);
            })
        },
    )
    .expect("the probe serves");
    ClockFile::at(dir.0.join(CLOCK_FILE_NAME))
        .write_probe_port(LAUNCH, probe.port())
        .expect("the port is recorded");
    scenario.pause_next(LAUNCH, "wait").expect("armed");
    scenario.hold_next(LAUNCH, "admit").expect("armed");

    scenario.disarm(LAUNCH).expect("disarmed");

    assert_eq!(
        released.load(Ordering::SeqCst),
        1,
        "the probe was told once"
    );
    assert!(!arm_file(&dir.0, LAUNCH).exists());
}

#[test]
fn disarming_a_node_that_holds_no_pause_tells_no_probe_and_a_node_without_a_probe_disarms() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    scenario.hold_next(LAUNCH, "admit").expect("armed");

    scenario
        .disarm(LAUNCH)
        .expect("a node without a probe holds no pause to wake");

    assert!(!arm_file(&dir.0, LAUNCH).exists());
}
