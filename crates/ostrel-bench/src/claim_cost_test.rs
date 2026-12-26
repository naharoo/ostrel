use std::cell::Cell;

use crate::command_stats::CommandStatsError;
use crate::valkey_reading::ReadingError;

use super::{
    ClaimCostError, ClaimWindow, CountError, claim_window, counts_of, measured, median_of,
    row_name, window_line,
};

const BEFORE: &str = "# Commandstats\r\n\
cmdstat_info:calls=3,usec=300,usec_per_call=100.00,rejected_calls=0,failed_calls=0\r\n\
cmdstat_evalsha:calls=10,usec=1000,usec_per_call=100.00,rejected_calls=0,failed_calls=0\r\n\
cmdstat_hget:calls=20,usec=100,usec_per_call=5.00,rejected_calls=0,failed_calls=0\r\n";

const AFTER: &str = "# Commandstats\r\n\
cmdstat_info:calls=4,usec=410,usec_per_call=102.50,rejected_calls=0,failed_calls=0\r\n\
cmdstat_evalsha:calls=11,usec=1230,usec_per_call=111.81,rejected_calls=0,failed_calls=0\r\n\
cmdstat_hget:calls=25,usec=140,usec_per_call=5.60,rejected_calls=0,failed_calls=0\r\n\
cmdstat_zadd:calls=3,usec=30,usec_per_call=10.00,rejected_calls=0,failed_calls=0\r\n";

fn window(scripts: u64, commands: u64, script_usec: u64) -> ClaimWindow {
    ClaimWindow {
        scripts,
        commands,
        script_usec,
    }
}

#[test]
fn a_window_counts_the_scripts_their_time_and_the_commands_they_ran_and_not_the_info_that_read_it()
{
    assert_eq!(
        ClaimWindow::between(BEFORE, AFTER).unwrap(),
        window(1, 8, 230)
    );
}

#[test]
fn a_window_counts_eval_beside_evalsha_as_scripts() {
    let before = "cmdstat_eval:calls=1,usec=10,usec_per_call=10.00,rejected_calls=0,failed_calls=0\r\n\
cmdstat_evalsha:calls=1,usec=10,usec_per_call=10.00,rejected_calls=0,failed_calls=0\r\n";
    let after = "cmdstat_eval:calls=3,usec=50,usec_per_call=16.00,rejected_calls=0,failed_calls=0\r\n\
cmdstat_evalsha:calls=2,usec=15,usec_per_call=7.00,rejected_calls=0,failed_calls=0\r\n";

    assert_eq!(
        ClaimWindow::between(before, after).unwrap(),
        window(3, 0, 45)
    );
}

#[test]
fn a_window_in_which_no_script_ran_is_an_error_and_not_a_claim_of_zero_cost() {
    let only_info =
        "cmdstat_info:calls=9,usec=900,usec_per_call=100.00,rejected_calls=0,failed_calls=0\r\n";

    assert_eq!(
        ClaimWindow::between(BEFORE, BEFORE),
        Err(ClaimCostError::NoScript)
    );
    assert_eq!(ClaimWindow::between("", ""), Err(ClaimCostError::NoScript));
    assert_eq!(
        ClaimWindow::between("", only_info),
        Err(ClaimCostError::NoScript)
    );
    assert_eq!(
        ClaimCostError::NoScript.to_string(),
        "the claim ran no script between the two readings: the window did not see it"
    );
}

#[test]
fn a_report_that_cannot_be_parsed_fails_the_window_naming_the_line() {
    let error = ClaimWindow::between("cmdstat_evalsha:calls=x", AFTER).unwrap_err();

    assert_eq!(
        error,
        ClaimCostError::Commands(CommandStatsError::Malformed(
            "cmdstat_evalsha:calls=x".to_owned()
        ))
    );
    assert_eq!(
        error.to_string(),
        "the command counters of the Backend: `cmdstat_evalsha:calls=x` is not a command line of a commandstats report"
    );
}

#[test]
fn counters_that_went_back_between_the_readings_fail_the_window() {
    let error = ClaimWindow::between(AFTER, BEFORE).unwrap_err();

    assert_eq!(
        error,
        ClaimCostError::Commands(CommandStatsError::WentBack("zadd".to_owned()))
    );
}

fn read_of<'a>(
    reports: &'a [Result<String, ReadingError>],
    reads: &'a Cell<usize>,
) -> impl AsyncFn() -> Result<String, ReadingError> + 'a {
    async move || {
        let read = reads.get();
        reads.set(read + 1);
        reports
            .get(read)
            .cloned()
            .expect("a read the test scripted")
    }
}

#[tokio::test]
async fn the_claim_is_read_before_and_after_and_its_own_result_comes_back_with_the_window() {
    let reads = Cell::new(0);
    let ran = Cell::new(0);
    let reports = [Ok(BEFORE.to_owned()), Ok(AFTER.to_owned())];

    let (window_of_claim, answer) = claim_window(read_of(&reports, &reads), async {
        ran.set(ran.get() + 1);
        "claimed"
    })
    .await
    .unwrap();

    assert_eq!(window_of_claim, window(1, 8, 230));
    assert_eq!(answer, "claimed");
    assert_eq!((reads.get(), ran.get()), (2, 1));
}

#[tokio::test]
async fn a_reading_that_fails_before_the_claim_fails_the_row_and_the_claim_is_not_run() {
    let reads = Cell::new(0);
    let ran = Cell::new(0);
    let reports = [Err(ReadingError::Backend("connection reset".to_owned()))];

    let failed = claim_window(read_of(&reports, &reads), async {
        ran.set(ran.get() + 1);
    })
    .await;

    assert_eq!(
        failed,
        Err(ClaimCostError::Read(ReadingError::Backend(
            "connection reset".to_owned()
        )))
    );
    assert_eq!((reads.get(), ran.get()), (1, 0));
}

#[tokio::test]
async fn a_reading_that_fails_after_the_claim_fails_the_row_and_never_reports_zero() {
    let reads = Cell::new(0);
    let ran = Cell::new(0);
    let reports = [
        Ok(BEFORE.to_owned()),
        Err(ReadingError::NoSection("commandstats")),
    ];

    let failed = claim_window(read_of(&reports, &reads), async {
        ran.set(ran.get() + 1);
    })
    .await;

    assert_eq!(
        failed,
        Err(ClaimCostError::Read(ReadingError::NoSection(
            "commandstats"
        )))
    );
    assert_eq!((reads.get(), ran.get()), (2, 1));
}

#[tokio::test]
async fn an_unparsable_report_read_after_the_claim_fails_the_row() {
    let reads = Cell::new(0);
    let reports = [Ok(BEFORE.to_owned()), Ok("not a report".to_owned())];

    let failed = claim_window(read_of(&reports, &reads), async {}).await;

    assert_eq!(
        failed,
        Err(ClaimCostError::Commands(CommandStatsError::Malformed(
            "not a report".to_owned()
        )))
    );
}

#[test]
fn the_counts_are_read_as_a_list_in_the_order_given() {
    assert_eq!(counts_of("1000,10000"), Ok(vec![1_000, 10_000]));
    assert_eq!(counts_of("30"), Ok(vec![30]));
    assert_eq!(counts_of(" 5 , 20 "), Ok(vec![5, 20]));
}

#[test]
fn a_count_of_zero_a_negative_one_or_none_at_all_is_refused_exactly() {
    assert_eq!(counts_of("0"), Err(CountError::Zero));
    assert_eq!(counts_of("10,0"), Err(CountError::Zero));
    assert_eq!(counts_of("-5"), Err(CountError::Negative("-5".to_owned())));
    assert_eq!(
        counts_of("10,-1"),
        Err(CountError::Negative("-1".to_owned()))
    );
    assert_eq!(
        counts_of("abc"),
        Err(CountError::NotANumber("abc".to_owned()))
    );
    assert_eq!(
        counts_of("1.5"),
        Err(CountError::NotANumber("1.5".to_owned()))
    );
    assert_eq!(counts_of(""), Err(CountError::Empty));
    assert_eq!(
        counts_of("10,,20"),
        Err(CountError::NotANumber(String::new()))
    );
    assert_eq!(counts_of("10,10"), Err(CountError::Twice(10)));
    assert_eq!(
        CountError::NotANumber("abc".to_owned()).to_string(),
        "`--running-attempts` has `abc`, which is not a number"
    );
    assert_eq!(
        CountError::Empty.to_string(),
        "`--running-attempts` names no count"
    );
    assert_eq!(
        CountError::Twice(10).to_string(),
        "`--running-attempts` names 10 twice"
    );
}

#[test]
fn the_row_without_running_attempts_is_always_measured_first() {
    assert_eq!(measured(&[1_000, 10_000]), [0, 1_000, 10_000]);
    assert_eq!(measured(&[3]), [0, 3]);
}

#[test]
fn a_row_is_named_by_how_many_attempts_run() {
    assert_eq!(row_name(0), "claim with 0 running attempts");
    assert_eq!(row_name(1), "claim with 1 running attempt");
    assert_eq!(row_name(10_000), "claim with 10000 running attempts");
}

#[test]
fn the_median_of_each_figure_is_taken_alone_and_the_mean_of_the_middle_two_when_even() {
    let windows = [window(1, 30, 400), window(1, 10, 900), window(2, 20, 100)];

    assert_eq!(median_of(&windows).unwrap(), window(1, 20, 400));
    assert_eq!(
        median_of(&[window(1, 10, 100), window(3, 20, 300)]).unwrap(),
        window(2, 15, 200)
    );
    assert_eq!(median_of(&[]), Err(ClaimCostError::NoWindows));
}

#[test]
fn a_count_is_told_with_the_median_commands_scripts_and_script_time_of_its_claims() {
    let windows = [window(1, 10, 100), window(1, 12, 120), window(1, 14, 140)];

    assert_eq!(
        window_line(1_000, &windows).unwrap(),
        "claim with 1000 running attempts: median of 3 claims: 1 scripts, 12 commands, 120 us of script time"
    );
}

#[tokio::test]
async fn a_window_with_another_script_than_the_one_expected_fails_the_row_with_the_count() {
    let reads = Cell::new(0);
    let reports = [Ok(BEFORE.to_owned()), Ok(AFTER.to_owned())];
    let failed = claim_window(2, read_of(&reports, &reads), async {}).await;
    assert_eq!(
        failed,
        Err(ClaimCostError::ScriptCount {
            expected: 2,
            found: 1
        })
    );
    assert_eq!(
        ClaimCostError::ScriptCount {
            expected: 2,
            found: 1
        }
        .to_string(),
        "the window holds 1 scripts where 2 were expected: something besides the claim ran in it, and its figures are not the claim's"
    );
}

#[tokio::test]
async fn a_window_with_several_scripts_where_one_is_expected_fails_and_never_counts_them_silently()
{
    let before =
        "cmdstat_evalsha:calls=1,usec=10,usec_per_call=10.00,rejected_calls=0,failed_calls=0\r\n";
    let after =
        "cmdstat_evalsha:calls=4,usec=50,usec_per_call=12.00,rejected_calls=0,failed_calls=0\r\n";
    let reads = Cell::new(0);
    let reports = [Ok(before.to_owned()), Ok(after.to_owned())];
    let failed = claim_window(1, read_of(&reports, &reads), async {}).await;
    assert_eq!(
        failed,
        Err(ClaimCostError::ScriptCount {
            expected: 1,
            found: 3
        })
    );
}
