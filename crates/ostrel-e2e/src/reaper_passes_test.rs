use super::*;

fn metrics_text(kind: &str, passes: usize) -> String {
    format!(
        "# TYPE ostrel_reaper_passes_total counter\nostrel_reaper_passes_total{{kind=\"{kind}\",node=\"n_1\"}} {passes}\n"
    )
}

#[test]
fn the_passes_a_node_made_are_read_from_its_counter_of_the_kind() {
    let text = format!(
        "{}{}ostrel_reaper_claims_total{{kind=\"retry_due\",node=\"n_1\"}} 9\n",
        metrics_text("retry_due", 4),
        metrics_text("wait", 7),
    );

    assert_eq!(passes_over(&text, "retry_due"), 4);
    assert_eq!(passes_over(&text, "wait"), 7);
    assert_eq!(passes_over(&text, "queue"), 0);
}

#[test]
fn a_node_that_has_begun_no_pass_has_begun_none() {
    assert_eq!(passes_over("", "retry_due"), 0);
}

#[test]
fn a_kind_whose_name_ends_a_longer_one_does_not_count_the_longer() {
    let text = metrics_text("attempt_timeout", 5);

    assert_eq!(passes_over(&text, "timeout"), 0);
}

#[test]
fn the_sweeps_a_node_began_are_read_from_its_counter_of_the_kind_and_not_from_a_reaper_s() {
    let text = format!(
        "# TYPE ostrel_sweeper_passes_total counter\n\
         ostrel_sweeper_passes_total{{kind=\"quotas\",node=\"n_1\"}} 6\n\
         ostrel_sweeper_passes_total{{kind=\"dedup\",node=\"n_1\"}} 2\n{}",
        metrics_text("quotas", 9),
    );

    assert_eq!(sweeps_over(&text, "quotas"), 6);
    assert_eq!(sweeps_over(&text, "dedup"), 2);
    assert_eq!(sweeps_over(&text, "calls"), 0);
    assert_eq!(passes_over(&text, "quotas"), 9);
}

#[test]
fn a_reaper_waits_at_most_its_interval_and_a_fifth_of_it() {
    assert_eq!(
        longest_reaper_wait(Duration::from_secs(1)),
        Duration::from_millis(1_200)
    );
    assert_eq!(
        longest_reaper_wait(Duration::from_millis(250)),
        Duration::from_millis(300)
    );
}

#[test]
fn a_sweeper_on_a_backend_that_expires_its_own_records_waits_ten_intervals_and_a_fifth_of_them() {
    assert_eq!(
        longest_sweeper_wait(Duration::from_secs(1)),
        Duration::from_secs(12)
    );
    assert_eq!(
        longest_sweeper_wait(Duration::from_millis(100)),
        Duration::from_millis(1_200)
    );
}
