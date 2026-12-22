use ostrel_e2e::redis::Redis;

use super::{Reading, ReadingError, info_of};

fn report(user: &str, system: &str, evalsha: (u64, u64)) -> String {
    format!(
        "# CPU\r\nused_cpu_sys:{system}\r\nused_cpu_user:{user}\r\n\r\n# Commandstats\r\ncmdstat_evalsha:calls={},usec={},usec_per_call=1.00,rejected_calls=0,failed_calls=0\r\ncmdstat_get:calls=5,usec=10,usec_per_call=2.00,rejected_calls=0,failed_calls=0\r\n",
        evalsha.0, evalsha.1
    )
}

#[test]
fn the_difference_of_two_readings_is_the_cpu_and_the_commands_between_them() {
    let before = Reading::parse(&report("10.000000", "4.000000", (100, 1_000))).expect("readable");
    let after = Reading::parse(&report("12.500000", "4.250000", (160, 1_900))).expect("readable");
    let delta = after.since(&before).expect("the counters moved forward");
    assert_eq!(delta.cpu.user, 2_500_000);
    assert_eq!(delta.cpu.system, 250_000);
    assert_eq!(delta.calls, 60);
    assert_eq!(delta.usec, 900);
    assert_eq!(
        delta.line("unary"),
        "valkey over unary: CPU 2500 ms user, 250 ms system; 60 commands in 900 us"
    );
}

#[test]
fn a_report_without_the_cpu_section_fails_the_row() {
    assert_eq!(
        Reading::parse("# Commandstats\r\ncmdstat_get:calls=1,usec=1,usec_per_call=1.00\r\n"),
        Err(ReadingError::NoSection("CPU"))
    );
    assert_eq!(
        ReadingError::NoSection("CPU").to_string(),
        "the INFO report of the Backend has no CPU section: the row is not measured"
    );
}

#[test]
fn a_report_without_the_command_counters_fails_the_row() {
    assert_eq!(
        Reading::parse("# CPU\r\nused_cpu_sys:1.0\r\nused_cpu_user:1.0\r\n"),
        Err(ReadingError::NoSection("Commandstats"))
    );
}

#[test]
fn an_empty_answer_fails_the_row_and_reports_no_zero() {
    assert_eq!(Reading::parse(""), Err(ReadingError::NoSection("CPU")));
}

#[test]
fn counters_that_went_back_are_a_restarted_backend_and_fail_the_row() {
    let before = Reading::parse(&report("10.000000", "4.000000", (100, 1_000))).expect("readable");
    let after = Reading::parse(&report("1.000000", "4.000000", (100, 1_000))).expect("readable");
    assert!(matches!(after.since(&before), Err(ReadingError::Cpu(_))));
    let after = Reading::parse(&report("11.000000", "4.000000", (50, 1_000))).expect("readable");
    assert!(matches!(
        after.since(&before),
        Err(ReadingError::Commands(_))
    ));
}

#[tokio::test]
async fn the_report_of_a_section_is_read_from_the_backend() {
    let redis = Redis::start().await.expect("a Redis starts");
    let report = info_of(redis.url(), "cpu").await.expect("INFO answers");
    assert!(report.contains("used_cpu_sys:"), "{report}");
    assert!(report.contains("used_cpu_user:"), "{report}");
}

#[tokio::test]
async fn the_report_of_everything_reads_as_a_reading() {
    let redis = Redis::start().await.expect("a Redis starts");
    let report = info_of(redis.url(), "everything")
        .await
        .expect("INFO answers");
    assert!(Reading::parse(&report).is_ok(), "{report}");
}

#[tokio::test]
async fn a_section_the_backend_does_not_know_fails_instead_of_reading_empty() {
    let redis = Redis::start().await.expect("a Redis starts");
    assert_eq!(
        info_of(redis.url(), "no-such-section").await,
        Err(ReadingError::NoSection("no-such-section"))
    );
}

#[tokio::test]
async fn a_url_that_is_not_one_fails_naming_it() {
    let failed = info_of("this is not a url", "cpu").await;
    assert!(matches!(failed, Err(ReadingError::Url(_))), "{failed:?}");
}

// The build carries both `ring` and `aws-lc-rs`, so rustls has no process default and a TLS client that does not name
// one panics inside redis-rs. The peer here speaks no TLS at all: the only acceptable outcome is an error.
#[tokio::test]
async fn a_tls_url_to_a_peer_that_speaks_no_tls_fails_with_an_error_and_never_panics() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a local port is free");
    let port = listener.local_addr().expect("the port is readable").port();
    std::thread::spawn(move || {
        while let Ok((socket, _)) = listener.accept() {
            drop(socket);
        }
    });
    let failed = info_of(&format!("rediss://127.0.0.1:{port}/#insecure"), "cpu").await;
    assert!(
        matches!(failed, Err(ReadingError::Backend(_))),
        "{failed:?}"
    );
}
