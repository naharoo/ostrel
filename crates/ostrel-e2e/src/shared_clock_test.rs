use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

use ostrel_backend::{Clock, SystemClock};
use ostrel_gateway_proto::identifiers::Ts;

use super::*;

const HALF_AN_HOUR: Duration = Duration::from_mins(30);

fn path() -> (tempdir_guard::Dir, PathBuf) {
    let dir = tempdir_guard::Dir::new();
    let path = dir.path().join("clock-offset");
    (dir, path)
}

mod tempdir_guard {
    use std::path::{Path, PathBuf};

    pub(super) struct Dir(PathBuf);

    impl Dir {
        pub(super) fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("ostrel-e2e-clock-{}", uuid::Uuid::now_v7()));
            std::fs::create_dir_all(&path).expect("a temporary directory");
            Self(path)
        }

        pub(super) fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            drop(std::fs::remove_dir_all(&self.0));
        }
    }
}

fn micros(ts: Ts) -> i64 {
    ts.unix_micros()
}

#[test]
fn a_clock_whose_file_does_not_exist_starts_at_the_system_clock_and_stands_still() {
    let (_dir, path) = path();
    let before = SystemClock.now();
    let clock = FileClock::new(path).expect("the clock is made");
    let after = SystemClock.now();

    let first = clock.now();
    let second = clock.now();

    assert_eq!(first, second);
    assert!(micros(before) <= micros(first) && micros(first) <= micros(after));
}

#[test]
fn a_new_clock_file_records_the_time_every_clock_of_the_cluster_starts_at() {
    let (_dir, path) = path();
    let before = SystemClock.now();

    let file = ClockFile::create(path).expect("the file is made");

    let started = file.started_at().expect("the file records its start");
    let after = SystemClock.now();
    assert!(micros(before) <= micros(started) && micros(started) <= micros(after));
}

#[test]
fn a_new_clock_file_holds_no_offset() {
    let (_dir, path) = path();

    let file = ClockFile::create(path).expect("the file is made");

    assert_eq!(file.offset(), Ok(Duration::ZERO));
}

#[test]
fn advances_add_up() {
    let (_dir, path) = path();
    let file = ClockFile::create(path).expect("the file is made");

    file.advance(HALF_AN_HOUR).expect("the file is written");
    file.advance(Duration::from_secs(60))
        .expect("the file is written");

    assert_eq!(file.offset(), Ok(HALF_AN_HOUR + Duration::from_secs(60)));
}

#[test]
fn a_clock_cannot_be_made_on_a_file_that_holds_no_number() {
    let (_dir, path) = path();
    ClockFile::create(path.clone()).expect("the file is made");
    std::fs::write(&path, "not a number").expect("the file is written by hand");

    let made = FileClock::new(path);

    assert_eq!(
        made.err(),
        Some(ClockFileError::Unreadable {
            content: "not a number".to_owned()
        })
    );
}

#[test]
fn a_clock_cannot_be_made_on_a_file_that_cannot_be_read() {
    let (_dir, path) = path();
    std::fs::create_dir(&path).expect("a directory stands where the file should be");

    let made = FileClock::new(path);

    assert!(
        matches!(made.err(), Some(ClockFileError::Io(_))),
        "an unreadable file is an I/O error"
    );
}

mod looking {
    use super::*;

    #[test]
    fn a_new_offset_is_carried_into_the_clock_and_reported_once() {
        let (_dir, path) = path();
        let file = ClockFile::create(path.clone()).expect("the file is made");
        let clock = FileClock::new(path).expect("the clock is made");
        let start = clock.now();
        let mut seen = None;
        file.advance(HALF_AN_HOUR).expect("the file is written");

        let first = look(&file, &clock, &mut seen);
        let again = look(&file, &clock, &mut seen);

        assert_eq!((first, again), (Ok(Some(HALF_AN_HOUR)), Ok(None)));
        assert_eq!(micros(clock.now()), micros(start) + 1_800_000_000);
    }

    #[test]
    fn a_file_that_holds_no_number_is_a_failure_of_the_look() {
        let (_dir, path) = path();
        let file = ClockFile::create(path.clone()).expect("the file is made");
        let clock = FileClock::new(path.clone()).expect("the clock is made");
        std::fs::write(&path, "not a number").expect("the file is written by hand");

        let looked = look(&file, &clock, &mut None);

        assert_eq!(
            looked,
            Err(ClockFileError::Unreadable {
                content: "not a number".to_owned()
            })
        );
    }

    #[test]
    fn a_file_that_is_gone_is_a_failure_of_the_look() {
        let (_dir, path) = path();
        let file = ClockFile::create(path.clone()).expect("the file is made");
        let clock = FileClock::new(path.clone()).expect("the clock is made");
        std::fs::remove_file(&path).expect("the file is removed");

        let looked = look(&file, &clock, &mut None);

        assert!(matches!(looked, Err(ClockFileError::Io(_))), "{looked:?}");
    }
}

#[test]
fn a_file_that_holds_no_number_is_an_error_to_read_as_an_offset() {
    let (_dir, path) = path();
    let file = ClockFile::create(path.clone()).expect("the file is made");

    std::fs::write(&path, "not a number").expect("the file is written by hand");

    assert_eq!(
        file.offset(),
        Err(ClockFileError::Unreadable {
            content: "not a number".to_owned()
        })
    );
}

#[test]
fn an_advance_that_passes_the_largest_time_is_refused() {
    let (_dir, path) = path();
    let file = ClockFile::create(path).expect("the file is made");

    assert_eq!(file.advance(Duration::MAX), Err(ClockFileError::Overflow));
    assert_eq!(file.offset(), Ok(Duration::ZERO));
}

#[test]
fn an_advance_on_a_file_that_is_gone_is_an_error() {
    let (dir, path) = path();
    let file = ClockFile::create(path).expect("the file is made");
    drop(dir);

    assert!(matches!(
        file.advance(HALF_AN_HOUR),
        Err(ClockFileError::Io(_))
    ));
}

#[test]
fn a_launch_that_acknowledged_an_offset_is_read_back_with_it_and_no_other_is() {
    let (_dir, path) = path();
    let file = ClockFile::create(path).expect("the file is made");

    file.acknowledge("launch-a", HALF_AN_HOUR)
        .expect("the acknowledgement is written");

    assert_eq!(file.acknowledged("launch-a"), Some(HALF_AN_HOUR));
    assert_eq!(file.acknowledged("launch-b"), None);
}

#[test]
fn a_later_acknowledgement_of_a_launch_replaces_its_earlier_one() {
    let (_dir, path) = path();
    let file = ClockFile::create(path).expect("the file is made");
    file.acknowledge("launch-a", HALF_AN_HOUR)
        .expect("the acknowledgement is written");

    file.acknowledge("launch-a", HALF_AN_HOUR * 2)
        .expect("the acknowledgement is written");

    assert_eq!(file.acknowledged("launch-a"), Some(HALF_AN_HOUR * 2));
}

#[test]
fn an_acknowledgement_that_is_no_offset_is_read_as_none() {
    let (dir, path) = path();
    let file = ClockFile::create(path).expect("the file is made");
    std::fs::write(dir.path().join("clock-ack-launch-a"), "soon").expect("the file is written");

    assert_eq!(file.acknowledged("launch-a"), None);
}

#[test]
fn a_file_a_cluster_made_is_opened_by_its_path_and_holds_the_offset_it_had() {
    let (_dir, path) = path();
    let made = ClockFile::create(path.clone()).expect("the file is made");
    made.advance(HALF_AN_HOUR).expect("the clock advances");

    let opened = ClockFile::at(path);

    assert_eq!(opened.offset(), Ok(HALF_AN_HOUR));
}

#[test]
fn an_acknowledgement_beyond_the_largest_offset_is_refused() {
    let (_dir, path) = path();
    let file = ClockFile::create(path).expect("the file is made");

    assert_eq!(
        file.acknowledge("launch-a", Duration::MAX),
        Err(ClockFileError::Overflow)
    );
}

mod stepping {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn an_offset_is_acknowledged_under_the_launch_token_after_the_clocks_have_read_it() {
        let (_dir, path) = path();
        let file = ClockFile::create(path.clone()).expect("the file is made");
        let clock = FileClock::new(path).expect("the clock is made");
        let mut seen = None;
        file.advance(HALF_AN_HOUR).expect("the file is written");
        let acknowledged_when_refreshed = Cell::new(Some(Duration::MAX));

        step(&file, &clock, "launch-a", &mut seen, || {
            acknowledged_when_refreshed.set(file.acknowledged("launch-a"));
        })
        .expect("the step succeeds");

        assert_eq!(acknowledged_when_refreshed.get(), None);
        assert_eq!(file.acknowledged("launch-a"), Some(HALF_AN_HOUR));
        assert_eq!(file.acknowledged("launch-b"), None);
    }

    #[test]
    fn an_offset_already_seen_is_neither_refreshed_nor_acknowledged_again() {
        let (_dir, path) = path();
        let file = ClockFile::create(path.clone()).expect("the file is made");
        let clock = FileClock::new(path).expect("the clock is made");
        let mut seen = Some(Duration::ZERO);
        let refreshes = Cell::new(0_u32);

        step(&file, &clock, "launch-a", &mut seen, || {
            refreshes.set(refreshes.get() + 1);
        })
        .expect("the step succeeds");

        assert_eq!(refreshes.get(), 0);
        assert_eq!(file.acknowledged("launch-a"), None);
    }

    #[test]
    fn an_acknowledgement_that_cannot_be_written_is_a_failure_of_the_step() {
        let (dir, path) = path();
        let file = ClockFile::create(path.clone()).expect("the file is made");
        let clock = FileClock::new(path).expect("the clock is made");
        std::fs::create_dir(dir.path().join("clock-ack-launch-a"))
            .expect("a directory stands where the acknowledgement should be");
        file.advance(HALF_AN_HOUR).expect("the file is written");

        let stepped = step(&file, &clock, "launch-a", &mut None, || {});

        assert!(matches!(stepped, Err(ClockFileError::Io(_))), "{stepped:?}");
    }
}

mod stands_still {
    use super::*;

    fn made(path: &std::path::Path) -> ClockFile {
        ClockFile::create(path.to_path_buf()).expect("the file is made")
    }

    fn read_twice(clock: &FileClock) -> (Ts, Ts) {
        let first = clock.now();
        let second = clock.now();
        (first, second)
    }

    #[test]
    fn a_clock_on_a_new_file_stands_still_at_the_time_the_file_was_made() {
        let (_dir, path) = path();
        let before = SystemClock.now();
        let _file = made(&path);
        let after = SystemClock.now();

        let clock = FileClock::new(path).expect("the clock is made");

        let (first, second) = read_twice(&clock);
        assert_eq!(first, second);
        assert!(micros(before) <= micros(first) && micros(first) <= micros(after));
    }

    #[test]
    fn every_clock_on_a_file_starts_at_the_same_time_whenever_it_is_made() {
        let (_dir, path) = path();
        let _file = made(&path);

        let early = FileClock::new(path.clone())
            .expect("the clock is made")
            .now();
        let late = FileClock::new(path).expect("the clock is made").now();

        assert_eq!(early, late);
    }

    #[test]
    fn a_clock_made_on_a_file_that_was_moved_starts_at_the_offset_of_the_file() {
        let (_dir, path) = path();
        let file = made(&path);
        let start = FileClock::new(path.clone())
            .expect("the clock is made")
            .now();
        file.advance(HALF_AN_HOUR).expect("the file is written");

        let read = FileClock::new(path).expect("the clock is made").now();

        assert_eq!(micros(read), micros(start) + 1_800_000_000);
    }

    #[test]
    fn an_advance_of_the_file_moves_no_clock_until_the_clock_adopts_the_offset() {
        let (_dir, path) = path();
        let file = made(&path);
        let clock = FileClock::new(path).expect("the clock is made");
        let start = clock.now();

        file.advance(HALF_AN_HOUR).expect("the file is written");
        let unmoved = clock.now();
        clock.adopt(HALF_AN_HOUR).expect("the offset is adopted");
        let moved = clock.now();

        assert_eq!(unmoved, start);
        assert_eq!(micros(moved), micros(start) + 1_800_000_000);
    }

    #[test]
    fn a_clock_never_goes_back_when_it_is_given_a_lower_offset() {
        let (_dir, path) = path();
        let _file = made(&path);
        let clock = FileClock::new(path).expect("the clock is made");
        let start = clock.now();
        clock.adopt(HALF_AN_HOUR).expect("the offset is adopted");
        let first = clock.now();

        clock
            .adopt(Duration::from_secs(5))
            .expect("the offset is adopted");

        assert_eq!(clock.now(), first);
        assert_eq!(micros(first), micros(start) + 1_800_000_000);
    }

    #[test]
    fn an_offset_beyond_the_largest_time_leaves_the_clock_where_it_was() {
        let (_dir, path) = path();
        let _file = made(&path);
        let clock = FileClock::new(path).expect("the clock is made");
        let start = clock.now();
        clock.adopt(HALF_AN_HOUR).expect("the offset is adopted");

        clock.adopt(Duration::MAX).expect("the offset is adopted");

        assert_eq!(micros(clock.now()), micros(start) + 1_800_000_000);
    }

    #[test]
    fn a_sleeper_on_the_file_clock_ends_when_the_clock_adopts_an_offset_that_reaches_it() {
        let (_dir, path) = path();
        let _file = made(&path);
        let clock = FileClock::new(path).expect("the clock is made");
        let until = Ts::try_from(micros(clock.now()) + 60_000_000).unwrap();
        let woken = Arc::new(AtomicUsize::new(0));
        let waker = Waker::from(Arc::new(Counting(Arc::clone(&woken))));
        let mut sleeper = clock.sleep_until(until);
        let poll = |sleeper: &mut ostrel_backend::Sleep<'_>| {
            Future::poll(sleeper.as_mut(), &mut Context::from_waker(&waker))
        };
        assert_eq!(poll(&mut sleeper), Poll::Pending);

        clock
            .adopt(Duration::from_secs(59))
            .expect("the offset is adopted");
        assert_eq!(woken.load(Ordering::SeqCst), 0);
        clock
            .adopt(Duration::from_secs(60))
            .expect("the offset is adopted");

        assert_eq!(woken.load(Ordering::SeqCst), 1);
        assert_eq!(poll(&mut sleeper), Poll::Ready(()));
    }

    struct Counting(Arc<AtomicUsize>);

    impl Wake for Counting {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
}

mod probe_of_a_launch {
    use std::collections::BTreeMap;
    use std::net::TcpListener;
    use std::sync::mpsc;

    use crate::armed_loops::Answer;
    use crate::probe::{ProbeError, serve};

    use super::*;

    fn tallied(count: u64) -> Answer {
        Answer {
            tallies: BTreeMap::from([("steps".to_owned(), count)]),
            ..Answer::default()
        }
    }

    #[test]
    fn a_launch_that_recorded_no_port_has_none() {
        let (_dir, path) = path();
        let file = ClockFile::create(path).expect("the file is made");

        assert_eq!(file.probe_port("launch-a"), Ok(None));
    }

    #[test]
    fn the_port_a_launch_recorded_is_read_back_under_its_token_only() {
        let (_dir, path) = path();
        let file = ClockFile::create(path).expect("the file is made");

        file.write_probe_port("launch-a", 41_234)
            .expect("the port is recorded");

        assert_eq!(file.probe_port("launch-a"), Ok(Some(41_234)));
        assert_eq!(file.probe_port("launch-b"), Ok(None));
    }

    #[test]
    fn a_port_file_that_holds_no_port_is_unreadable() {
        let (_dir, path) = path();
        let file = ClockFile::create(path.clone()).expect("the file is made");
        std::fs::write(path.with_file_name("clock-probe-launch-a"), "not a port\n")
            .expect("the file is written");

        assert_eq!(
            file.probe_port("launch-a"),
            Err(ClockFileError::Unreadable {
                content: "not a port\n".to_owned()
            })
        );
    }

    #[test]
    fn a_launch_without_a_probe_cannot_be_asked() {
        let (_dir, path) = path();
        let file = ClockFile::create(path).expect("the file is made");

        assert_eq!(
            file.answer("launch-a"),
            Err(ClockFileError::NoProbe {
                token: "launch-a".to_owned()
            })
        );
    }

    #[test]
    fn a_launch_with_a_probe_answers_from_a_state_read_after_the_ask() {
        let (_dir, path) = path();
        let file = ClockFile::create(path).expect("the file is made");
        let listener = TcpListener::bind("127.0.0.1:0").expect("a listener");
        let steps = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let source = {
            let steps = Arc::clone(&steps);
            Arc::new(move || tallied(steps.load(Ordering::SeqCst)))
        };
        let probe =
            serve(&listener, "launch-a", source, Arc::new(|| {})).expect("the probe serves");
        file.write_probe_port("launch-a", probe.port())
            .expect("the port is recorded");
        steps.store(4, Ordering::SeqCst);

        assert_eq!(file.answer("launch-a"), Ok(tallied(4)));
    }

    #[test]
    fn a_nudge_of_a_launch_without_a_probe_is_nothing_to_do_and_with_one_reaches_it() {
        let (_dir, path) = path();
        let file = ClockFile::create(path).expect("the file is made");
        assert_eq!(file.nudge("launch-a"), Ok(()));
        let listener = TcpListener::bind("127.0.0.1:0").expect("a listener");
        let (ran, running) = mpsc::channel();
        let ran = Mutex::new(ran);
        let advance: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            ran.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .send(())
                .expect("the test listens");
        });
        let probe = serve(&listener, "launch-a", Arc::new(Answer::default), advance)
            .expect("the probe serves");
        file.write_probe_port("launch-a", probe.port())
            .expect("the port is recorded");

        assert_eq!(file.nudge("launch-a"), Ok(()));

        running
            .recv_timeout(Duration::from_secs(30))
            .expect("the advance ran");
    }
    #[test]
    fn an_ask_of_a_launch_whose_recorded_port_another_launch_answers_on_is_refused() {
        let (_dir, path) = path();
        let file = ClockFile::create(path).expect("the file is made");
        let listener = TcpListener::bind("127.0.0.1:0").expect("a listener");
        let probe = serve(
            &listener,
            "launch-b",
            Arc::new(Answer::default),
            Arc::new(|| {}),
        )
        .expect("the probe serves");
        file.write_probe_port("launch-a", probe.port())
            .expect("the port of the other launch is recorded under the dead one");

        assert_eq!(
            file.answer("launch-a"),
            Err(ClockFileError::Probe(ProbeError::Refused(
                "loops launch-a".to_owned()
            )))
        );
    }

    fn refusing_port() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a listener");
        let port = listener.local_addr().expect("an address").port();
        drop(listener);
        port
    }

    #[tokio::test]
    async fn a_refused_nudge_of_a_node_that_exits_after_the_refusal_is_nothing_to_do() {
        let (_dir, path) = path();
        let file = ClockFile::create(path).expect("the file is made");
        file.write_probe_port("launch-a", refusing_port())
            .expect("the port is recorded");
        let checks = std::sync::atomic::AtomicU32::new(0);
        let exits_at_the_third_look = || checks.fetch_add(1, Ordering::SeqCst) >= 2;

        let nudged = file
            .nudge_a_node_that_may_be_ending(
                "launch-a",
                exits_at_the_third_look,
                Duration::from_secs(30),
            )
            .await;

        assert_eq!(nudged, Ok(()));
        assert_eq!(
            checks.load(Ordering::SeqCst),
            3,
            "the node was looked at until it was gone"
        );
    }

    #[tokio::test]
    async fn a_refused_nudge_of_a_node_that_stays_up_fails_with_the_refusal_once_the_bound_passed()
    {
        let (_dir, path) = path();
        let file = ClockFile::create(path).expect("the file is made");
        file.write_probe_port("launch-a", refusing_port())
            .expect("the port is recorded");

        let nudged = file
            .nudge_a_node_that_may_be_ending("launch-a", || false, Duration::from_millis(100))
            .await;

        assert!(
            matches!(nudged, Err(ClockFileError::Probe(ProbeError::Io(_)))),
            "{nudged:?}"
        );
    }
}

mod until_acknowledged {
    use super::*;

    const MOVED_TO: Duration = Duration::from_secs(5);
    const WHAT: &str = "a responder reading the moved clock";
    const BOUND: Duration = Duration::from_millis(200);
    const FAR: Duration = Duration::from_secs(30);

    #[tokio::test]
    async fn a_launch_that_acknowledged_the_move_is_waited_for_no_longer() {
        let (_dir, path) = path();
        let file = ClockFile::create(path).expect("the file is made");
        file.acknowledge("launch-a", MOVED_TO).expect("recorded");

        let waited = file
            .until_acknowledged(WHAT, "launch-a", MOVED_TO, || true, FAR)
            .await;

        assert_eq!(waited, Ok(()));
    }

    #[tokio::test]
    async fn a_process_that_ended_before_it_recorded_its_probe_port_is_not_waited_for() {
        let (_dir, path) = path();
        let file = ClockFile::create(path).expect("the file is made");

        let waited = file
            .until_acknowledged(WHAT, "launch-a", MOVED_TO, || false, FAR)
            .await;

        assert_eq!(waited, Ok(()));
    }

    #[tokio::test]
    async fn a_process_that_ended_and_whose_port_another_listener_holds_is_not_waited_for() {
        let (_dir, path) = path();
        let file = ClockFile::create(path).expect("the file is made");
        let holder = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a listener");
        let port = holder.local_addr().expect("an address").port();
        let _accepting = tokio::spawn(async move {
            let mut kept = Vec::new();
            while let Ok((connection, _from)) = holder.accept().await {
                kept.push(connection);
            }
        });
        file.write_probe_port("launch-a", port).expect("recorded");

        let waited = file
            .until_acknowledged(WHAT, "launch-a", MOVED_TO, || false, FAR)
            .await;

        assert_eq!(waited, Ok(()));
    }

    #[tokio::test]
    async fn a_process_still_running_that_never_acknowledges_fails_at_the_bound_naming_the_wait() {
        let (_dir, path) = path();
        let file = ClockFile::create(path).expect("the file is made");

        let waited = file
            .until_acknowledged(WHAT, "launch-a", MOVED_TO, || true, BOUND)
            .await;

        assert_eq!(
            waited,
            Err(crate::wait::Stalled {
                what: WHAT,
                within: BOUND
            })
        );
    }

    #[tokio::test]
    async fn an_acknowledgement_of_an_earlier_move_does_not_end_the_wait() {
        let (_dir, path) = path();
        let file = ClockFile::create(path).expect("the file is made");
        file.acknowledge("launch-a", Duration::from_micros(4_999_999))
            .expect("recorded");

        let waited = file
            .until_acknowledged(WHAT, "launch-a", MOVED_TO, || true, BOUND)
            .await;

        assert_eq!(
            waited,
            Err(crate::wait::Stalled {
                what: WHAT,
                within: BOUND
            })
        );
    }
}
