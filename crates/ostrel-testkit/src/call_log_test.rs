use super::*;

#[test]
fn a_log_nobody_recorded_into_holds_no_calls() {
    let log: CallLog<String> = CallLog::new();

    assert_eq!(log.recorded(), Vec::<String>::new());
}

#[test]
fn a_log_holds_the_calls_in_the_order_they_were_recorded() {
    let log = CallLog::new();

    log.record("first");
    log.record("second");
    log.record("first");

    assert_eq!(log.recorded(), ["first", "second", "first"]);
}

#[test]
fn a_clone_of_a_log_records_into_the_same_calls() {
    let log = CallLog::new();
    let handler_side = log.clone();

    handler_side.record(1);
    log.record(2);

    assert_eq!(log.recorded(), [1, 2]);
    assert_eq!(handler_side.recorded(), [1, 2]);
}

#[test]
fn a_log_records_calls_from_other_threads() {
    let log = CallLog::new();
    let threads: Vec<_> = (0..8)
        .map(|number| {
            let log = log.clone();
            std::thread::spawn(move || log.record(number))
        })
        .collect();
    for thread in threads {
        thread.join().expect("a recording thread does not panic");
    }

    let mut recorded = log.recorded();
    recorded.sort_unstable();
    assert_eq!(recorded, [0, 1, 2, 3, 4, 5, 6, 7]);
}

#[test]
fn a_log_whose_calls_are_not_clone_still_clones() {
    struct Unclonable;
    let log = CallLog::new();
    let handler_side = log.clone();

    handler_side.record(Unclonable);

    assert_eq!(log.count(), 1);
}

#[tokio::test]
async fn waiting_for_calls_already_recorded_answers_at_once() {
    let log = CallLog::new();
    log.record("first");
    log.record("second");

    assert_eq!(log.wait_for(2).await, ["first", "second"]);
}

#[tokio::test]
async fn waiting_for_calls_answers_when_the_last_one_arrives_from_another_task() {
    let log = CallLog::new();
    let waiting = tokio::spawn({
        let log = log.clone();
        async move { log.wait_for(3).await }
    });

    log.record(1);
    tokio::task::yield_now().await;
    log.record(2);
    log.record(3);

    assert_eq!(waiting.await.expect("the waiter does not panic"), [1, 2, 3]);
}

#[tokio::test]
async fn waiting_for_no_calls_answers_with_whatever_was_recorded() {
    let log = CallLog::new();
    log.record(7);

    assert_eq!(log.wait_for(0).await, [7]);
}

#[test]
fn a_default_log_is_an_empty_one() {
    let log: CallLog<u8> = CallLog::default();

    assert_eq!(log.count(), 0);
}
