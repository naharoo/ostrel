use std::process::{Child, Command};
use std::time::Duration;

use super::{
    CpuError, CpuMicros, CpuTicks, ProcError, RedisCpuError, StatError, ThreadStat, Window,
    WindowError, clients_line, cpu_by_thread_name, micros_of_ticks, parse_redis_clients,
    parse_redis_cpu, parse_redis_reads, reads_line, section_of, thread_report, threads_in,
    threads_of, ticks_of,
};
use crate::command_stats::CommandStats;

fn micros(user: u64, system: u64) -> CpuMicros {
    CpuMicros { user, system }
}

fn thread(name: &str, user: u64, system: u64) -> ThreadStat {
    ThreadStat {
        name: name.to_owned(),
        ticks: CpuTicks { user, system },
    }
}

/// The fields of `/proc/<pid>/stat` after the name, from the state (field 3) to the last of those the harness
/// never reads, with `utime` and `stime` as fields 14 and 15.
fn stat_line(name: &str, utime: &str, stime: &str) -> String {
    format!(
        "4242 ({name}) S 1 4242 4242 0 -1 4194560 100 0 0 0 {utime} {stime} 0 0 20 0 8 0 1000 1000000 500 18446744073709551615"
    )
}

#[test]
fn a_stat_line_gives_the_name_and_the_user_and_system_ticks_of_a_thread() {
    let parsed = ThreadStat::parse(&stat_line("tokio-runtime-w", "250", "75"));
    assert_eq!(parsed, Ok(thread("tokio-runtime-w", 250, 75)));
}

#[test]
fn a_name_with_spaces_and_parentheses_ends_at_the_last_parenthesis() {
    let parsed = ThreadStat::parse(&stat_line("a b) (c", "3", "4"));
    assert_eq!(parsed, Ok(thread("a b) (c", 3, 4)));
}

#[test]
fn a_stat_line_without_a_name_in_parentheses_is_refused() {
    let refused = ThreadStat::parse("4242 S 1 4242");
    assert_eq!(refused, Err(StatError::NoName));
}

#[test]
fn a_stat_line_that_stops_before_the_system_ticks_is_refused() {
    let refused = ThreadStat::parse("4242 (node) S 1 4242 4242 0 -1 4194560 100 0 0 0 7");
    assert_eq!(refused, Err(StatError::TooFewFields { found: 12 }));
}

#[test]
fn user_ticks_that_are_not_a_number_are_refused() {
    let refused = ThreadStat::parse(&stat_line("node", "many", "4"));
    assert_eq!(
        refused,
        Err(StatError::NotATickCount {
            field: "utime",
            text: "many".to_owned()
        })
    );
}

#[test]
fn system_ticks_that_are_not_a_number_are_refused() {
    let refused = ThreadStat::parse(&stat_line("node", "3", "-4"));
    assert_eq!(
        refused,
        Err(StatError::NotATickCount {
            field: "stime",
            text: "-4".to_owned()
        })
    );
}

#[test]
fn ticks_are_microseconds_at_the_rate_the_machine_counts_them() {
    let converted = micros_of_ticks(
        CpuTicks {
            user: 250,
            system: 75,
        },
        100,
    );
    assert_eq!(converted, Ok(micros(2_500_000, 750_000)));
}

#[test]
fn a_rate_of_zero_ticks_a_second_is_refused() {
    let refused = micros_of_ticks(CpuTicks { user: 1, system: 1 }, 0);
    assert_eq!(refused, Err(CpuError::NoTicksPerSecond));
}

#[test]
fn ticks_whose_microseconds_do_not_fit_are_refused() {
    let refused = micros_of_ticks(
        CpuTicks {
            user: u64::MAX,
            system: 0,
        },
        100,
    );
    assert_eq!(refused, Err(CpuError::TooManyTicks));
}

#[test]
fn the_cpu_between_two_readings_is_their_difference() {
    let between = micros(900, 70).since(micros(400, 20));
    assert_eq!(between, Ok(micros(500, 50)));
}

#[test]
fn a_user_time_that_went_back_is_refused() {
    let refused = micros(399, 70).since(micros(400, 20));
    assert_eq!(refused, Err(CpuError::User));
}

#[test]
fn a_system_time_that_went_back_is_refused() {
    let refused = micros(900, 19).since(micros(400, 20));
    assert_eq!(refused, Err(CpuError::System));
}

#[test]
fn the_cpu_of_a_reading_is_the_sum_of_user_and_system() {
    assert_eq!(micros(900, 70).total(), 970);
}

const INFO_CPU: &str = "# CPU\r\nused_cpu_sys:12.345678\r\nused_cpu_user:3.000009\r\n\
used_cpu_sys_children:0.001000\r\nused_cpu_user_children:0.002000\r\n";

#[test]
fn the_cpu_of_redis_is_read_in_microseconds_from_its_info() {
    assert_eq!(parse_redis_cpu(INFO_CPU), Ok(micros(3_000_009, 12_345_678)));
}

#[test]
fn a_fraction_shorter_than_six_digits_is_microseconds_all_the_same() {
    let parsed = parse_redis_cpu("used_cpu_sys:3.5\r\nused_cpu_user:7\r\n");
    assert_eq!(parsed, Ok(micros(7_000_000, 3_500_000)));
}

#[test]
fn an_info_without_the_system_cpu_is_refused() {
    let refused = parse_redis_cpu("used_cpu_user:7.000000\r\n");
    assert_eq!(refused, Err(RedisCpuError::Missing("used_cpu_sys")));
}

#[test]
fn an_info_without_the_user_cpu_is_refused() {
    let refused = parse_redis_cpu("used_cpu_sys:7.000000\r\n");
    assert_eq!(refused, Err(RedisCpuError::Missing("used_cpu_user")));
}

#[test]
fn a_cpu_that_is_not_a_number_is_refused() {
    let refused = parse_redis_cpu("used_cpu_sys:lots\r\nused_cpu_user:7.000000\r\n");
    assert_eq!(
        refused,
        Err(RedisCpuError::NotSeconds {
            key: "used_cpu_sys",
            text: "lots".to_owned()
        })
    );
}

#[test]
fn a_fraction_longer_than_six_digits_is_refused_and_not_rounded() {
    let refused = parse_redis_cpu("used_cpu_sys:1.1234567\r\nused_cpu_user:7.000000\r\n");
    assert_eq!(
        refused,
        Err(RedisCpuError::NotSeconds {
            key: "used_cpu_sys",
            text: "1.1234567".to_owned()
        })
    );
}

fn at(threads: &[(u32, ThreadStat)]) -> Vec<(u32, ThreadStat)> {
    threads.to_vec()
}

#[test]
fn the_threads_of_a_name_are_added_and_the_names_ordered_by_their_cpu_then_by_name() {
    let before = at(&[
        (1, thread("worker", 10, 0)),
        (2, thread("worker", 20, 10)),
        (3, thread("redis-io", 5, 5)),
        (4, thread("alpha", 0, 0)),
    ]);
    let after = at(&[
        (1, thread("worker", 110, 0)),
        (2, thread("worker", 120, 10)),
        (3, thread("redis-io", 55, 5)),
        (4, thread("alpha", 100, 0)),
    ]);
    let grouped = cpu_by_thread_name(&before, &after, 100).expect("the threads only went forward");
    assert_eq!(
        grouped,
        vec![
            ("worker".to_owned(), micros(2_000_000, 0)),
            ("alpha".to_owned(), micros(1_000_000, 0)),
            ("redis-io".to_owned(), micros(500_000, 0)),
        ]
    );
}

#[test]
fn a_thread_that_began_after_the_first_reading_counts_from_zero() {
    let before = at(&[(1, thread("worker", 10, 0))]);
    let after = at(&[
        (1, thread("worker", 10, 0)),
        (9, thread("blocking", 30, 20)),
    ]);
    let grouped = cpu_by_thread_name(&before, &after, 100).expect("the threads only went forward");
    assert_eq!(
        grouped,
        vec![("blocking".to_owned(), micros(300_000, 200_000))]
    );
}

#[test]
fn a_thread_that_ended_before_the_second_reading_adds_nothing() {
    let before = at(&[(1, thread("worker", 10, 0)), (2, thread("gone", 50, 50))]);
    let after = at(&[(1, thread("worker", 40, 0))]);
    let grouped = cpu_by_thread_name(&before, &after, 100).expect("the threads only went forward");
    assert_eq!(grouped, vec![("worker".to_owned(), micros(300_000, 0))]);
}

#[test]
fn a_thread_whose_ticks_went_back_is_refused() {
    let before = at(&[(1, thread("worker", 10, 0))]);
    let after = at(&[(1, thread("worker", 9, 0))]);
    assert_eq!(
        cpu_by_thread_name(&before, &after, 100),
        Err(CpuError::User)
    );
}

fn commands(evalsha: (u64, u64), publish: (u64, u64), hello: (u64, u64)) -> CommandStats {
    CommandStats::parse(&format!(
        "cmdstat_evalsha:calls={},usec={},usec_per_call=0,rejected_calls=0,failed_calls=0\r\n\
cmdstat_publish:calls={},usec={},usec_per_call=0,rejected_calls=0,failed_calls=0\r\n\
cmdstat_hello:calls={},usec={},usec_per_call=0,rejected_calls=0,failed_calls=0\r\n",
        evalsha.0, evalsha.1, publish.0, publish.1, hello.0, hello.1
    ))
    .expect("the report is well formed")
}

fn window() -> Window {
    Window {
        calls: 2_000,
        wall: Duration::from_secs(4),
        node_cpus: 2,
        node: micros(6_000_000, 2_000_000),
        redis: micros(1_500_000, 500_000),
        commands: commands((22_000, 1_600_000), (8_000, 4_000), (0, 0)),
    }
}

#[test]
fn a_window_says_where_the_cpu_of_the_node_and_of_redis_went_per_call() {
    let lines = window().report().expect("the window has calls and time");
    assert_eq!(
        lines[..2],
        [
            "node cpu: 3.000 ms user + 1.000 ms system per call; 2.00 CPUs of its 2 busy over the 4.000 s window (100%)",
            "redis cpu: 0.750 ms user + 0.250 ms system per call; 0.50 CPUs busy over the window (50%)",
        ]
    );
}

#[test]
fn a_window_lists_the_commands_redis_ran_per_call_with_the_slowest_first() {
    let lines = window().report().expect("the window has calls and time");
    assert_eq!(
        lines[2..],
        [
            "redis command evalsha: 11.00 per call, 800.0 us of server time per call",
            "redis command publish: 4.00 per call, 2.0 us of server time per call",
            "redis commands counted per call: 15.00, those a script runs included",
        ]
    );
}

#[test]
fn a_command_that_never_ran_in_the_window_is_not_listed() {
    let lines = window().report().expect("the window has calls and time");
    assert!(lines.iter().all(|line| !line.contains("hello")));
}

#[test]
fn a_window_without_calls_is_refused() {
    let refused = Window {
        calls: 0,
        ..window()
    }
    .report();
    assert_eq!(refused, Err(WindowError::NoCalls));
}

#[test]
fn a_window_without_time_is_refused() {
    let refused = Window {
        wall: Duration::ZERO,
        ..window()
    }
    .report();
    assert_eq!(refused, Err(WindowError::NoTime));
}

#[test]
fn a_window_tells_its_rate_and_how_long_a_call_is_in_the_system_by_the_calls_in_flight() {
    let headline = window().headline(64);
    assert_eq!(
        headline.as_deref(),
        Ok(
            "2000 calls in 4.000 s with 64 in flight: 500.0 calls/s, 128.000 ms in the system per call on average (calls in flight over the rate)"
        )
    );
}

#[test]
fn a_window_with_none_in_flight_is_refused() {
    assert_eq!(window().headline(0), Err(WindowError::NoneInFlight));
}

#[test]
fn a_headline_of_a_window_without_calls_or_time_is_refused() {
    let no_calls = Window {
        calls: 0,
        ..window()
    };
    let no_time = Window {
        wall: Duration::ZERO,
        ..window()
    };
    assert_eq!(no_calls.headline(1), Err(WindowError::NoCalls));
    assert_eq!(no_time.headline(1), Err(WindowError::NoTime));
}

#[test]
fn the_threads_of_a_node_are_told_per_call_and_in_cpus() {
    let threads = vec![
        ("worker".to_owned(), micros(2_000_000, 1_000_000)),
        ("alpha".to_owned(), micros(600_000, 0)),
    ];
    let lines = thread_report(&threads, 2_000, Duration::from_secs(4));
    assert_eq!(
        lines,
        Ok(vec![
            "node threads named worker: 1.500 ms per call, 0.75 CPUs".to_owned(),
            "node threads named alpha: 0.300 ms per call, 0.15 CPUs".to_owned(),
        ])
    );
}

#[test]
fn threads_of_a_window_without_calls_or_time_are_refused() {
    let threads = vec![("worker".to_owned(), micros(1, 1))];
    assert_eq!(
        thread_report(&threads, 0, Duration::from_secs(4)),
        Err(WindowError::NoCalls)
    );
    assert_eq!(
        thread_report(&threads, 1, Duration::ZERO),
        Err(WindowError::NoTime)
    );
}

#[test]
fn the_network_reads_of_redis_are_read_from_its_stats() {
    let parsed =
        parse_redis_reads("# Stats\r\ntotal_reads_processed:1234\r\ntotal_writes_processed:99\r\n");
    assert_eq!(parsed, Ok(1_234));
}

#[test]
fn stats_without_the_reads_are_refused() {
    let refused = parse_redis_reads("# Stats\r\ntotal_writes_processed:99\r\n");
    assert_eq!(
        refused,
        Err(RedisCpuError::Missing("total_reads_processed"))
    );
}

#[test]
fn reads_that_are_not_a_count_are_refused() {
    let refused = parse_redis_reads("total_reads_processed:-5\r\n");
    assert_eq!(
        refused,
        Err(RedisCpuError::NotACount {
            key: "total_reads_processed",
            text: "-5".to_owned()
        })
    );
}

#[test]
fn the_reads_of_a_window_are_told_per_call() {
    assert_eq!(
        reads_line(15_000, 2_000).as_deref(),
        Ok(
            "redis network reads per call: 7.50 (a read takes in one command or several the node sent together)"
        )
    );
}

#[test]
fn the_reads_of_a_window_without_calls_are_refused() {
    assert_eq!(reads_line(15_000, 0), Err(WindowError::NoCalls));
}

struct Sleeper(Child);

impl Drop for Sleeper {
    fn drop(&mut self) {
        drop(self.0.kill());
        drop(self.0.wait());
    }
}

#[test]
fn the_threads_of_a_running_process_are_read_from_proc_with_their_names() {
    let sleeper = Sleeper(
        Command::new("sleep")
            .arg("600")
            .spawn()
            .expect("sleep starts"),
    );
    let threads = threads_of(sleeper.0.id()).expect("the process is running and readable");
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].0, sleeper.0.id());
    assert_eq!(threads[0].1.name, "sleep");
}

struct TaskRoot(std::path::PathBuf);

impl TaskRoot {
    fn new(test: &str) -> Self {
        let root = std::env::temp_dir().join(format!("ostrel-bench-{test}-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&root));
        std::fs::create_dir_all(&root).expect("the root is created");
        Self(root)
    }

    fn thread(&self, entry: &str, stat: Option<&str>) {
        let directory = self.0.join(entry);
        std::fs::create_dir_all(&directory).expect("the thread directory is created");
        if let Some(stat) = stat {
            std::fs::write(directory.join("stat"), stat).expect("the stat is written");
        }
    }
}

impl Drop for TaskRoot {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

#[test]
fn a_directory_of_threads_that_does_not_exist_is_refused_with_what_the_machine_said() {
    let missing = std::env::temp_dir().join(format!("no-such-tasks-{}", std::process::id()));

    assert_eq!(
        threads_in(&missing),
        Err(ProcError::Unreadable {
            what: missing.display().to_string(),
            reason: "No such file or directory (os error 2)".to_owned(),
        })
    );
}

#[test]
fn a_thread_whose_stat_vanished_is_skipped_and_the_others_are_read_in_thread_order() {
    let root = TaskRoot::new("vanished-stat");
    root.thread("20", Some(&stat_line("late", "1", "2")));
    root.thread("10", None);
    root.thread("5", Some(&stat_line("early", "3", "4")));

    assert_eq!(
        threads_in(&root.0),
        Ok(vec![(5, thread("early", 3, 4)), (20, thread("late", 1, 2))])
    );
}

#[test]
fn an_entry_that_is_not_a_thread_id_is_skipped() {
    let root = TaskRoot::new("not-a-thread");
    root.thread("self", Some(&stat_line("ignored", "9", "9")));
    root.thread("-1", Some(&stat_line("ignored", "9", "9")));
    root.thread("7", Some(&stat_line("worker", "1", "1")));

    assert_eq!(threads_in(&root.0), Ok(vec![(7, thread("worker", 1, 1))]));
}

#[test]
fn a_thread_whose_stat_line_is_malformed_is_refused_with_its_id_and_what_is_wrong() {
    let root = TaskRoot::new("malformed-stat");
    root.thread("7", Some("7 no name here"));

    assert_eq!(
        threads_in(&root.0),
        Err(ProcError::Stat {
            thread: 7,
            error: StatError::NoName
        })
    );
}

#[test]
fn a_thread_whose_ticks_are_not_a_number_is_refused_with_its_id_and_the_field() {
    let root = TaskRoot::new("bad-ticks");
    root.thread("9", Some(&stat_line("worker", "x", "2")));

    assert_eq!(
        threads_in(&root.0),
        Err(ProcError::Stat {
            thread: 9,
            error: StatError::NotATickCount {
                field: "utime",
                text: "x".to_owned()
            }
        })
    );
}

#[test]
fn the_ticks_a_second_are_read_from_what_getconf_answered() {
    assert_eq!(ticks_of(Ok("100\n".to_owned())), Ok(100));
}

#[test]
fn a_getconf_that_did_not_run_is_refused_with_why() {
    assert_eq!(
        ticks_of(Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no getconf here"
        ))),
        Err(ProcError::Ticks(
            "getconf did not run: no getconf here".to_owned()
        ))
    );
}

#[test]
fn a_getconf_answer_that_is_not_a_count_is_refused_with_what_it_said() {
    for answer in ["undefined\n", "-5\n", "", "1.5\n"] {
        assert_eq!(
            ticks_of(Ok(answer.to_owned())),
            Err(ProcError::Ticks(format!(
                "getconf answered `{}`",
                answer.trim()
            ))),
            "{answer:?}"
        );
    }
}

#[test]
fn seconds_whose_microseconds_do_not_fit_are_refused() {
    assert_eq!(
        parse_redis_cpu("used_cpu_user:18446744073709551615\nused_cpu_sys:0\n"),
        Err(RedisCpuError::NotSeconds {
            key: "used_cpu_user",
            text: "18446744073709551615".to_owned()
        })
    );
}

#[test]
fn seconds_that_fit_until_the_fraction_is_added_are_refused() {
    assert_eq!(
        parse_redis_cpu("used_cpu_user:18446744073709.551616\nused_cpu_sys:0\n"),
        Err(RedisCpuError::NotSeconds {
            key: "used_cpu_user",
            text: "18446744073709.551616".to_owned()
        })
    );
    assert_eq!(
        parse_redis_cpu("used_cpu_user:18446744073709.551615\nused_cpu_sys:0\n"),
        Ok(micros(u64::MAX, 0))
    );
}

const EVERYTHING: &str = "# Server\r\nredis_version:7.0.15\r\n\r\n# Clients\r\nconnected_clients:3\r\nblocked_clients:0\r\n\r\n# Stats\r\ntotal_reads_processed:1000\r\n\r\n# CPU\r\nused_cpu_sys:1.500000\r\nused_cpu_user:2.250000\r\n\r\n# Commandstats\r\ncmdstat_evalsha:calls=4,usec=100,usec_per_call=25.00,rejected_calls=0,failed_calls=0\r\ncmdstat_publish:calls=2,usec=6,usec_per_call=3.00,rejected_calls=0,failed_calls=0\r\n\r\n# Keyspace\r\ndb0:keys=1,expires=0,avg_ttl=0\r\n";

#[test]
fn a_section_of_one_report_is_its_lines_between_its_header_and_the_next() {
    assert_eq!(
        section_of(EVERYTHING, "Commandstats").as_deref(),
        Some(
            "cmdstat_evalsha:calls=4,usec=100,usec_per_call=25.00,rejected_calls=0,failed_calls=0\ncmdstat_publish:calls=2,usec=6,usec_per_call=3.00,rejected_calls=0,failed_calls=0"
        )
    );
    assert_eq!(
        section_of(EVERYTHING, "Clients").as_deref(),
        Some("connected_clients:3\nblocked_clients:0")
    );
}

#[test]
fn the_last_section_of_a_report_ends_with_it() {
    assert_eq!(
        section_of("# Stats\r\na:1\r\n# Keyspace\r\ndb0:keys=1\r\n", "Keyspace").as_deref(),
        Some("db0:keys=1")
    );
}

#[test]
fn a_section_the_report_does_not_have_is_none() {
    assert_eq!(section_of(EVERYTHING, "Replication"), None);
}

#[test]
fn a_header_is_matched_whole_and_not_as_a_prefix() {
    assert_eq!(section_of("# Clientsx\r\na:1\r\n", "Clients"), None);
}

#[test]
fn the_cpu_and_the_reads_are_read_from_the_whole_report_as_from_their_sections() {
    assert_eq!(
        parse_redis_cpu(EVERYTHING),
        Ok(micros(2_250_000, 1_500_000))
    );
    assert_eq!(parse_redis_reads(EVERYTHING), Ok(1_000));
}

#[test]
fn the_connected_clients_are_read_from_the_whole_report() {
    assert_eq!(parse_redis_clients(EVERYTHING), Ok(3));
}

#[test]
fn a_report_without_the_connected_clients_is_refused() {
    assert_eq!(
        parse_redis_clients("# Stats\r\na:1\r\n"),
        Err(RedisCpuError::Missing("connected_clients"))
    );
}

#[test]
fn connected_clients_that_are_not_a_count_are_refused() {
    assert_eq!(
        parse_redis_clients("connected_clients:many\r\n"),
        Err(RedisCpuError::NotACount {
            key: "connected_clients",
            text: "many".to_owned()
        })
    );
}

#[test]
fn the_clients_of_redis_are_told_with_the_one_of_the_reading_included() {
    assert_eq!(
        clients_line(3),
        "redis connected clients at the end of the window: 3 (the connection of the reading itself included)"
    );
}
