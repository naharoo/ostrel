use ostrel_backend::types::{CallState, QueueGroup};
use ostrel_proto::identifiers::{CallId, OpId};

use super::*;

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
    let node = FileInterference::of_process(dir.0.clone(), 7);

    assert!(node.delivers(&call_changed()));
    assert!(!node.holds("dispatch"));
    assert_eq!(
        Interventions::in_dir(dir.0.clone())
            .acknowledged(7)
            .expect("nothing was said"),
        Vec::<String>::new()
    );
}

#[test]
fn an_armed_kind_is_dropped_and_acknowledged_and_another_kind_is_delivered() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_process(dir.0.clone(), 7);
    scenario
        .drop_notifications(7, "CallChanged")
        .expect("armed");

    assert!(!node.delivers(&call_changed()));
    assert!(node.delivers(&enqueued()));
    assert_eq!(
        scenario.acknowledged(7).expect("said"),
        ["dropped CallChanged"]
    );
}

#[test]
fn every_notification_of_an_armed_kind_is_dropped_and_each_is_acknowledged() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_process(dir.0.clone(), 7);
    scenario
        .drop_notifications(7, "CallChanged")
        .expect("armed");

    assert!(!node.delivers(&call_changed()));
    assert!(!node.delivers(&call_changed()));
    assert_eq!(
        scenario.acknowledged(7).expect("said"),
        ["dropped CallChanged", "dropped CallChanged"]
    );
}

#[test]
fn a_held_method_is_held_and_acknowledged_and_another_method_is_not() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_process(dir.0.clone(), 7);
    scenario.hold(7, "dispatch").expect("armed");

    assert!(node.holds("dispatch"));
    assert!(!node.holds("admit"));
    assert_eq!(scenario.acknowledged(7).expect("said"), ["held dispatch"]);
}

#[test]
fn a_method_the_backend_never_holds_is_refused_loudly_and_arms_nothing() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());

    let refused = scenario
        .hold(7, "admit")
        .expect_err("a hold the node would never apply is refused");

    assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(
        refused.to_string(),
        "the node holds no call of the Backend method `admit`; only `dispatch` can be held"
    );
    assert!(!FileInterference::of_process(dir.0.clone(), 7).holds("admit"));
}

#[test]
fn a_hold_does_not_drop_and_a_drop_does_not_hold() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_process(dir.0.clone(), 7);
    scenario.hold(7, "dispatch").expect("armed");
    scenario.drop_notifications(7, "Enqueued").expect("armed");

    assert!(node.delivers(&call_changed()));
    assert!(!node.holds("Enqueued"));
    assert!(!node.delivers(&enqueued()));
    assert!(node.holds("dispatch"));
}

#[test]
fn the_arm_file_of_another_process_does_not_touch_this_node() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    scenario
        .drop_notifications(8, "CallChanged")
        .expect("armed");
    scenario.hold(8, "dispatch").expect("armed");
    let node = FileInterference::of_process(dir.0.clone(), 7);

    assert!(node.delivers(&call_changed()));
    assert!(!node.holds("dispatch"));
    assert_eq!(
        scenario.acknowledged(7).expect("said"),
        Vec::<String>::new()
    );
}

#[test]
fn a_disarmed_node_delivers_again_and_disarming_a_node_never_armed_is_not_an_error() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    let node = FileInterference::of_process(dir.0.clone(), 7);
    scenario
        .drop_notifications(7, "CallChanged")
        .expect("armed");
    assert!(!node.delivers(&call_changed()));

    scenario.disarm(7).expect("disarmed");
    scenario.disarm(9).expect("a node never armed is disarmed");

    assert!(node.delivers(&call_changed()));
}

#[test]
#[should_panic(expected = "the chaos arm file holds `explode CallChanged`, which is no directive")]
fn an_arm_file_with_an_unknown_directive_is_refused_loudly() {
    let dir = Dir::new();
    std::fs::write(arm_file(&dir.0, 7), "explode CallChanged\n").expect("written");

    FileInterference::of_process(dir.0.clone(), 7).delivers(&call_changed());
}

#[test]
#[should_panic(expected = "the chaos arm file holds `drop`, which is no directive")]
fn an_arm_file_with_a_directive_that_names_nothing_is_refused_loudly() {
    let dir = Dir::new();
    std::fs::write(arm_file(&dir.0, 7), "drop\n").expect("written");

    FileInterference::of_process(dir.0.clone(), 7).delivers(&call_changed());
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
    let node = FileInterference::of_process(dir.0.clone(), 7);
    scenario
        .drop_notifications(7, "CallChanged")
        .expect("armed");
    assert!(!node.delivers(&call_changed()));

    scenario
        .until_acknowledged(7, "dropped CallChanged")
        .await
        .expect("the node said it");
}

#[tokio::test(start_paused = true)]
async fn a_scenario_that_the_node_never_answers_is_told_what_it_waited_for() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());

    let stalled = scenario
        .until_acknowledged(7, "dropped CallChanged")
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
    let node = FileInterference::of_process(dir.0.clone(), 7);
    std::fs::write(arm_file(&dir.0, 7), "hold dispatch").expect("a partial line is written");

    assert!(!node.holds("dispatch"));

    std::fs::write(arm_file(&dir.0, 7), "hold dispatch\n").expect("the line is ended");
    assert!(node.holds("dispatch"));
}

#[test]
fn arming_leaves_every_directive_in_the_arm_file_and_no_other_file() {
    let dir = Dir::new();
    let scenario = Interventions::in_dir(dir.0.clone());
    scenario.hold(7, "dispatch").expect("armed");
    scenario
        .drop_notifications(7, "CallChanged")
        .expect("armed");

    assert_eq!(
        std::fs::read_to_string(arm_file(&dir.0, 7)).expect("the arm file"),
        "hold dispatch\ndrop CallChanged\n"
    );
    let mut files: Vec<_> = std::fs::read_dir(&dir.0)
        .expect("the directory")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    files.sort();
    assert_eq!(files, [std::ffi::OsString::from("chaos-7.arm")]);
}
