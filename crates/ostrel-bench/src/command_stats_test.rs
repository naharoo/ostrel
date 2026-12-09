use super::{CommandStat, CommandStats, CommandStatsError};

const REPORT: &str = "# Commandstats\r\n\
cmdstat_evalsha:calls=1200,usec=96000,usec_per_call=80.00,rejected_calls=0,failed_calls=0\r\n\
cmdstat_publish:calls=30,usec=300,usec_per_call=10.00,rejected_calls=0,failed_calls=0\r\n\
\r\n";

fn stat(calls: u64, usec: u64) -> CommandStat {
    CommandStat { calls, usec }
}

#[test]
fn a_report_gives_the_calls_and_the_time_of_each_command() {
    let parsed = CommandStats::parse(REPORT).expect("the report is well formed");
    assert_eq!(parsed.get("evalsha"), stat(1200, 96_000));
    assert_eq!(parsed.get("publish"), stat(30, 300));
}

#[test]
fn a_command_the_report_does_not_name_ran_never() {
    let parsed = CommandStats::parse(REPORT).expect("the report is well formed");
    assert_eq!(parsed.get("eval"), stat(0, 0));
}

#[test]
fn an_empty_report_is_a_report_of_no_command() {
    let parsed = CommandStats::parse("# Commandstats\r\n").expect("an empty report is well formed");
    assert_eq!(parsed.get("evalsha"), stat(0, 0));
}

#[test]
fn a_line_without_the_calls_is_refused() {
    let refused = CommandStats::parse("cmdstat_evalsha:usec=5\r\n");
    assert_eq!(
        refused,
        Err(CommandStatsError::Malformed(
            "cmdstat_evalsha:usec=5".to_owned()
        ))
    );
}

#[test]
fn a_count_that_is_not_a_number_is_refused() {
    let refused = CommandStats::parse("cmdstat_evalsha:calls=many,usec=5\r\n");
    assert_eq!(
        refused,
        Err(CommandStatsError::Malformed(
            "cmdstat_evalsha:calls=many,usec=5".to_owned()
        ))
    );
}

#[test]
fn a_line_that_is_no_command_line_is_refused() {
    let refused = CommandStats::parse("evalsha 12\r\n");
    assert_eq!(
        refused,
        Err(CommandStatsError::Malformed("evalsha 12".to_owned()))
    );
}

#[test]
fn since_subtracts_the_earlier_report_command_by_command() {
    let earlier = CommandStats::parse(REPORT).expect("the report is well formed");
    let later = CommandStats::parse(
        "cmdstat_evalsha:calls=1500,usec=126000\r\ncmdstat_publish:calls=30,usec=300\r\ncmdstat_get:calls=4,usec=8\r\n",
    )
    .expect("the report is well formed");
    let between = later.since(&earlier).expect("the counters only grew");
    assert_eq!(between.get("evalsha"), stat(300, 30_000));
    assert_eq!(between.get("publish"), stat(0, 0));
    assert_eq!(between.get("get"), stat(4, 8));
}

#[test]
fn since_refuses_counters_that_went_back() {
    let earlier = CommandStats::parse(REPORT).expect("the report is well formed");
    let later = CommandStats::parse(
        "cmdstat_evalsha:calls=10,usec=800\r\ncmdstat_publish:calls=30,usec=300\r\n",
    )
    .expect("the report is well formed");
    assert_eq!(
        later.since(&earlier),
        Err(CommandStatsError::WentBack("evalsha".to_owned()))
    );
}

#[test]
fn since_refuses_a_command_the_later_report_lost() {
    let earlier = CommandStats::parse(REPORT).expect("the report is well formed");
    let later = CommandStats::parse("cmdstat_evalsha:calls=1200,usec=96000\r\n")
        .expect("the report is well formed");
    assert_eq!(
        later.since(&earlier),
        Err(CommandStatsError::WentBack("publish".to_owned()))
    );
}

#[test]
fn every_command_the_report_names_is_listed_by_name() {
    let parsed = CommandStats::parse(REPORT).expect("the report is well formed");
    let listed: Vec<_> = parsed.iter().collect();
    assert_eq!(
        listed,
        vec![("evalsha", stat(1200, 96_000)), ("publish", stat(30, 300))]
    );
}
