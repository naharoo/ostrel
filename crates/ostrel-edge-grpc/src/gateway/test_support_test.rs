use super::*;

fn reached() {
    tracing::info!("a callsite first reached on a thread without a logger");
}

#[test]
fn a_callsite_first_reached_on_a_thread_without_a_logger_is_still_captured_by_the_thread_that_has_one()
 {
    let (logs, _logger) = capturing_logs();

    std::thread::spawn(reached)
        .join()
        .expect("the other thread ends");
    reached();

    assert!(
        logs.line_with("a callsite first reached on a thread without a logger")
            .is_some(),
        "{}",
        logs.text()
    );
}
