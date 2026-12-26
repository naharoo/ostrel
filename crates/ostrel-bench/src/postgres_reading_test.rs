use ostrel_e2e::postgres::{PostgresStack, Route, ServerSettings};
use ostrel_e2e::redis::Limits;

use crate::postgres::SERVER_CONFIG;
use crate::postgres_reading::{Reading, ReadingError, read};

const ROW: &str = "100|2|30|40|5|600|7000|80|9000\n";
const LATER_ROW: &str = "110|3|33|44|6|650|7900|95|9600\n";

#[test]
fn a_row_of_the_server_and_the_cpu_of_its_container_are_a_reading() {
    let reading = Reading::parse(ROW, 12_000).unwrap();
    let later = Reading::parse(LATER_ROW, 17_000).unwrap();

    let delta = later.since(&reading).unwrap();

    assert_eq!(
        delta.line("unary call, 1 in flight"),
        "postgres over unary call, 1 in flight: CPU 5 ms; 10 commits, 1 rollbacks; rows 3 inserted, 4 updated, 1 deleted; blocks 900 hit, 50 read (pg_stat_database); 15 statements in 0 ms (pg_stat_statements)"
    );
}

#[test]
fn the_statement_time_is_told_in_milliseconds_from_the_microseconds_of_the_server() {
    let before = Reading::parse("0|0|0|0|0|0|0|0|1000\n", 0).unwrap();
    let after = Reading::parse("0|0|0|0|0|0|0|4|3500000\n", 0).unwrap();

    assert!(
        after
            .since(&before)
            .unwrap()
            .line("row")
            .ends_with("4 statements in 3499 ms (pg_stat_statements)")
    );
}

#[test]
fn a_row_with_another_number_of_columns_is_refused_with_the_count() {
    let refused = Reading::parse("1|2|3\n", 0).unwrap_err();

    assert_eq!(refused, ReadingError::Columns { got: 3 });
    assert_eq!(
        refused.to_string(),
        "the reading of the server has 3 columns, not 9: the row is not measured"
    );
}

#[test]
fn a_column_that_is_no_number_is_refused_by_name() {
    let refused = Reading::parse("1|2|3|4|5|6|7|8|many\n", 0).unwrap_err();

    assert_eq!(refused, ReadingError::NotANumber("many".to_owned()));
    assert_eq!(
        refused.to_string(),
        "`many` is not a number in the reading of the server: the row is not measured"
    );
}

#[test]
fn an_empty_answer_is_a_row_the_server_did_not_give() {
    assert_eq!(
        Reading::parse("\n", 0).unwrap_err(),
        ReadingError::Columns { got: 0 }
    );
}

#[test]
fn a_counter_that_went_back_is_a_server_that_was_reset_and_fails_the_row() {
    let earlier = Reading::parse(LATER_ROW, 17_000).unwrap();
    let later = Reading::parse(ROW, 12_000).unwrap();

    assert_eq!(
        later.since(&earlier).unwrap_err(),
        ReadingError::WentBack("commits")
    );
    let cpu_back = Reading::parse(LATER_ROW, 1).unwrap();
    assert_eq!(
        cpu_back
            .since(&Reading::parse(ROW, 12_000).unwrap())
            .unwrap_err(),
        ReadingError::WentBack("cpu")
    );
}

#[tokio::test]
async fn a_local_server_is_read_for_its_statements_and_the_limits_of_its_container() {
    let stack = PostgresStack::start_with(
        Route::Direct,
        ServerSettings {
            limits: Some(Limits {
                cpus: 2,
                memory_bytes: 3 * 1024 * 1024 * 1024,
            }),
            config: Some(SERVER_CONFIG.to_owned()),
            ..ServerSettings::default()
        },
    )
    .await
    .unwrap();

    let before = read(&stack).await.unwrap();
    for _ in 0..5 {
        stack.sql("SELECT 42").await.unwrap();
    }
    let after = read(&stack).await.unwrap();
    let delta = after.since(&before).unwrap();

    assert_eq!(delta.statements, 5);
    assert!(
        delta
            .line("five statements")
            .starts_with("postgres over five statements: CPU "),
        "{}",
        delta.line("five statements")
    );
    assert_eq!(
        stack.cgroup_limits().await.unwrap(),
        "200000 100000 3221225472"
    );
    let refused = stack.sql("SELECT nothing_of_the_kind").await.unwrap_err();
    assert!(
        refused.to_string().contains("nothing_of_the_kind"),
        "{refused}"
    );
}
