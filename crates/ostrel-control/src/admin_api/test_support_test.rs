use super::*;

fn reached() {
    tracing::info!("a callsite first reached on a thread without a logger");
}

#[test]
fn a_callsite_first_reached_on_a_thread_without_a_logger_is_still_captured_by_the_thread_that_has_one()
 {
    let log = CapturedLog::default();
    let _guard = log.guard();

    std::thread::spawn(reached)
        .join()
        .expect("the other thread ends");
    reached();

    let written = log.text();
    assert!(
        written.contains("a callsite first reached on a thread without a logger"),
        "{written}"
    );
}
