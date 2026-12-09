use std::cell::Cell;

use super::*;

#[tokio::test(start_paused = true)]
async fn until_answers_the_first_found_value_after_asking_again() {
    let asked = Cell::new(0_u32);

    let found = until("the third look", Duration::from_secs(5), || {
        asked.set(asked.get() + 1);
        std::future::ready((asked.get() == 3).then_some("found"))
    })
    .await;

    assert_eq!(found, Ok("found"));
    assert_eq!(asked.get(), 3);
}

#[tokio::test(start_paused = true)]
async fn until_stalls_naming_what_it_waited_for_when_the_condition_never_holds() {
    let found = until::<(), _, _>(
        "a condition that never holds",
        Duration::from_secs(1),
        || std::future::ready(None),
    )
    .await;

    assert_eq!(
        found,
        Err(Stalled {
            what: "a condition that never holds",
            within: Duration::from_secs(1),
        })
    );
}

#[tokio::test(start_paused = true)]
async fn bounded_answers_a_future_that_finishes_in_time() {
    let answered = bounded("a quick answer", Duration::from_secs(1), async { 7 }).await;

    assert_eq!(answered, Ok(7));
}

#[tokio::test(start_paused = true)]
async fn bounded_stalls_on_a_future_that_never_finishes() {
    let answered = bounded(
        "a future that never finishes",
        Duration::from_secs(2),
        std::future::pending::<()>(),
    )
    .await;

    assert_eq!(
        answered,
        Err(Stalled {
            what: "a future that never finishes",
            within: Duration::from_secs(2),
        })
    );
}

#[test]
fn a_stall_says_what_did_not_happen_and_for_how_long() {
    let stalled = Stalled {
        what: "the node getting ready",
        within: Duration::from_secs(3),
    };

    assert_eq!(
        stalled.to_string(),
        "the node getting ready did not happen within 3s"
    );
}

const WARNED: &str = r#"{"level":"WARN","msg":"a due entry was not handled; it comes due again","entry":"Dispatch"}"#;
const FAILED: &str = r#"{"level":"ERROR","msg":"the waiters stopped their passes"}"#;
const INFORMED: &str = r#"{"level":"INFO","msg":"this node is ready"}"#;

#[test]
fn only_the_warnings_and_errors_of_a_node_are_alarms() {
    let alarms = Alarms::new();

    for line in [
        INFORMED,
        WARNED,
        r#"{"level":"DEBUG","msg":"a reaper handled what was due"}"#,
        FAILED,
        "thread 'main' panicked at src/main.rs:1:1",
        "",
    ] {
        alarms.note(line);
    }

    assert_eq!(alarms.lines(), vec![WARNED.to_owned(), FAILED.to_owned()]);
}

#[test]
fn a_stall_that_no_node_warned_about_is_the_plain_message() {
    let stalled = Stalled {
        what: "the node getting ready",
        within: Duration::from_secs(3),
    };

    assert_eq!(
        stalled.describe(&Alarms::new()),
        "the node getting ready did not happen within 3s"
    );
}

#[test]
fn a_stall_names_the_warnings_and_errors_the_nodes_logged_oldest_first() {
    let alarms = Alarms::new();
    alarms.note(WARNED);
    alarms.note(FAILED);
    let stalled = Stalled {
        what: "the call ending",
        within: Duration::from_secs(3),
    };

    assert_eq!(
        stalled.describe(&alarms),
        format!(
            "the call ending did not happen within 3s; the nodes warned or failed while the scenario ran:\n  {WARNED}\n  {FAILED}"
        )
    );
}

#[test]
fn a_stall_shows_the_latest_alarms_and_counts_the_earlier_ones() {
    let alarms = Alarms::new();
    for number in 0..(SHOWN_ALARMS + 3) {
        alarms.note(&format!(r#"{{"level":"WARN","msg":"warning {number}"}}"#));
    }
    let stalled = Stalled {
        what: "the call ending",
        within: Duration::from_secs(3),
    };

    let described = stalled.describe(&alarms);

    let shown: Vec<&str> = described.lines().skip(1).collect();
    assert_eq!(shown.len(), SHOWN_ALARMS + 1);
    assert_eq!(shown[0], "  (3 earlier lines left out)");
    assert_eq!(shown[1], r#"  {"level":"WARN","msg":"warning 3"}"#);
    assert_eq!(
        shown[SHOWN_ALARMS],
        format!(
            r#"  {{"level":"WARN","msg":"warning {}"}}"#,
            SHOWN_ALARMS + 2
        )
    );
}

#[test]
fn a_stall_printed_for_debugging_names_the_alarms_too_because_a_failed_scenario_prints_it_so() {
    let alarms = Alarms::new();
    let stalled = Stalled {
        what: "the call ending",
        within: Duration::from_secs(3),
    };
    let plain = stalled.debug_with(&alarms);
    alarms.note(WARNED);

    let alarmed = stalled.debug_with(&alarms);

    assert_eq!(plain, r#"Stalled { what: "the call ending", within: 3s }"#);
    assert_eq!(
        alarmed,
        format!(
            "Stalled {{ what: \"the call ending\", within: 3s }}; the nodes warned or failed while the scenario ran:\n  {WARNED}"
        )
    );
}

const KEEPALIVE: Duration = Duration::from_secs(1);

async fn keepalives_then_the_frame(keepalives: u32) -> Result<&'static str, std::io::Error> {
    for _keepalive in 0..keepalives {
        tokio::time::sleep(KEEPALIVE).await;
    }
    Ok("the frame")
}

#[tokio::test(start_paused = true)]
async fn a_read_that_only_gets_keepalives_fails_at_the_bound_naming_what_it_waited_for() {
    let failed = read_within(
        "a progress frame",
        Duration::from_secs(5),
        keepalives_then_the_frame(1000),
    )
    .await
    .expect_err("the frame comes after the bound");

    assert_eq!(
        failed.to_string(),
        "a progress frame did not happen within 5s"
    );
}

#[tokio::test(start_paused = true)]
async fn a_read_whose_frame_comes_after_some_keepalives_inside_the_bound_answers_it() {
    let frame = read_within(
        "a progress frame",
        Duration::from_secs(5),
        keepalives_then_the_frame(3),
    )
    .await
    .expect("the frame comes inside the bound");

    assert_eq!(frame, "the frame");
}

#[tokio::test(start_paused = true)]
async fn a_read_that_fails_inside_the_bound_fails_with_its_own_error() {
    let failed = read_within("a progress frame", Duration::from_secs(5), async {
        Err::<(), _>(std::io::Error::other("the stream ended"))
    })
    .await
    .expect_err("the read failed");

    assert_eq!(failed.to_string(), "the stream ended");
}
