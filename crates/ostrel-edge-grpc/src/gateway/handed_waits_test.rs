use std::task::Poll;
use std::time::Duration;

use super::*;
use crate::gateway::waits::Sleeping;

async fn is_pending(sleeping: &mut Sleeping) -> bool {
    std::future::poll_fn(|context| Poll::Ready(sleeping.as_mut().poll(context).is_pending())).await
}

#[tokio::test]
async fn a_sleep_is_recorded_as_it_is_asked_for_and_lasts_until_the_test_ends_it() {
    let handed = HandedWait::new();
    let wait = handed.wait();

    let mut sleeping = wait.sleep(Duration::from_secs(7));

    assert_eq!(handed.asked_at_least(1).await, vec![Duration::from_secs(7)]);
    assert!(is_pending(&mut sleeping).await);
    handed.end(0);
    sleeping.await;
}

#[tokio::test]
async fn ending_one_sleep_leaves_the_others_asleep() {
    let handed = HandedWait::new();
    let wait = handed.wait();
    let mut first = wait.sleep(Duration::from_secs(1));
    let mut second = wait.sleep(Duration::from_secs(2));

    handed.end(1);
    second.as_mut().await;

    assert!(is_pending(&mut first).await);
    assert_eq!(
        handed.durations(),
        vec![Duration::from_secs(1), Duration::from_secs(2)]
    );
}

#[tokio::test]
#[should_panic(expected = "the sleep was asked for and not ended yet")]
async fn ending_a_sleep_twice_is_refused() {
    let handed = HandedWait::new();
    let _sleeping = handed.wait().sleep(Duration::from_secs(1));
    handed.end(0);
    handed.end(0);
}

#[tokio::test]
#[should_panic(expected = "the sleep was asked for and not ended yet")]
async fn ending_a_sleep_nobody_asked_for_is_refused() {
    HandedWait::new().end(0);
}

#[tokio::test]
async fn the_wait_of_an_instance_records_the_id_and_sleeps_on_the_same_record() {
    let handed = HandedWait::new();

    let mut sleeping = handed
        .wait()
        .for_instance("call-1")
        .sleep(Duration::from_secs(3));

    assert_eq!(handed.instances(), vec!["call-1".to_owned()]);
    assert_eq!(handed.asked_at_least(1).await, vec![Duration::from_secs(3)]);
    handed.end(0);
    sleeping.as_mut().await;
}

#[tokio::test]
async fn an_instance_is_held_until_the_last_clone_of_its_wait_is_dropped() {
    let handed = HandedWait::new();
    let instance = handed.wait().for_instance("call-1");
    let clone = instance.clone();

    assert_eq!(handed.held_instances(), vec!["call-1".to_owned()]);
    drop(instance);
    assert_eq!(handed.held_instances(), vec!["call-1".to_owned()]);
    drop(clone);

    assert_eq!(handed.held_instances(), Vec::<String>::new());
    assert_eq!(handed.instances(), vec!["call-1".to_owned()]);
    handed.until_no_instance_holds_its_wait().await;
}

#[tokio::test]
async fn two_instances_of_one_id_are_held_one_each() {
    let handed = HandedWait::new();
    let wait = handed.wait();
    let first = wait.for_instance("call-1");
    let second = wait.for_instance("call-1");

    drop(first);

    assert_eq!(handed.held_instances(), vec!["call-1".to_owned()]);
    drop(second);
    assert_eq!(handed.held_instances(), Vec::<String>::new());
}
