use std::time::Duration;

use ostrel_backend::{Clock, SystemClock};
use ostrel_proto::identifiers::Ts;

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
fn a_clock_whose_file_does_not_exist_reads_the_system_clock() {
    let (_dir, path) = path();
    let clock = FileClock::new(path);

    let before = SystemClock.now();
    let read = clock.now();
    let after = SystemClock.now();

    assert!(micros(before) <= micros(read) && micros(read) <= micros(after));
}

#[test]
fn a_new_clock_file_holds_no_offset() {
    let (_dir, path) = path();

    let file = ClockFile::create(path).expect("the file is made");

    assert_eq!(file.offset(), Ok(Duration::ZERO));
}

#[test]
fn a_clock_made_on_a_file_that_was_moved_starts_at_the_offset_of_the_file() {
    let (_dir, path) = path();
    let file = ClockFile::create(path.clone()).expect("the file is made");
    file.advance(HALF_AN_HOUR).expect("the file is written");

    let before = SystemClock.now();
    let read = FileClock::new(path).now();
    let after = SystemClock.now();

    assert!(
        micros(read) >= micros(before) + 1_800_000_000
            && micros(read) <= micros(after) + 1_800_000_000,
        "{read:?}"
    );
}

#[test]
fn an_advance_of_the_file_moves_no_clock_until_the_clock_adopts_the_offset() {
    let (_dir, path) = path();
    let file = ClockFile::create(path.clone()).expect("the file is made");
    let clock = FileClock::new(path);

    file.advance(HALF_AN_HOUR).expect("the file is written");
    let unmoved = clock.now();
    let after_unmoved = SystemClock.now();
    let before = SystemClock.now();
    clock.adopt(HALF_AN_HOUR);
    let moved = clock.now();
    let after = SystemClock.now();

    assert!(micros(unmoved) <= micros(after_unmoved), "{unmoved:?}");
    assert!(
        micros(moved) >= micros(before) + 1_800_000_000
            && micros(moved) <= micros(after) + 1_800_000_000,
        "{moved:?}"
    );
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
fn a_clock_never_goes_back_when_it_is_given_a_lower_offset() {
    let (_dir, path) = path();
    let clock = FileClock::new(path);
    clock.adopt(HALF_AN_HOUR);
    let first = clock.now();

    clock.adopt(Duration::from_secs(5));
    let second = clock.now();

    assert!(micros(second) >= micros(first), "{first:?} then {second:?}");
}

#[test]
fn a_clock_made_on_a_file_that_holds_no_number_reads_the_system_clock() {
    let (_dir, path) = path();
    std::fs::write(&path, "not a number").expect("the file is written by hand");
    let clock = FileClock::new(path);

    let before = SystemClock.now();
    let read = clock.now();
    let after = SystemClock.now();

    assert!(micros(before) <= micros(read) && micros(read) <= micros(after));
}

#[test]
fn an_offset_beyond_the_largest_time_leaves_the_clock_where_it_was() {
    let (_dir, path) = path();
    let clock = FileClock::new(path);
    clock.adopt(HALF_AN_HOUR);

    clock.adopt(Duration::MAX);
    let before = SystemClock.now();
    let read = clock.now();
    let after = SystemClock.now();

    assert!(
        micros(read) >= micros(before) + 1_800_000_000
            && micros(read) <= micros(after) + 1_800_000_000,
        "{read:?}"
    );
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
fn a_process_that_acknowledged_an_offset_is_read_back_with_it_and_no_other_is() {
    let (_dir, path) = path();
    let file = ClockFile::create(path).expect("the file is made");

    file.acknowledge(41, HALF_AN_HOUR)
        .expect("the acknowledgement is written");

    assert_eq!(file.acknowledged(41), Some(HALF_AN_HOUR));
    assert_eq!(file.acknowledged(42), None);
}

#[test]
fn a_later_acknowledgement_of_a_process_replaces_its_earlier_one() {
    let (_dir, path) = path();
    let file = ClockFile::create(path).expect("the file is made");
    file.acknowledge(41, HALF_AN_HOUR)
        .expect("the acknowledgement is written");

    file.acknowledge(41, HALF_AN_HOUR * 2)
        .expect("the acknowledgement is written");

    assert_eq!(file.acknowledged(41), Some(HALF_AN_HOUR * 2));
}

#[test]
fn an_acknowledgement_that_is_no_offset_is_read_as_none() {
    let (dir, path) = path();
    let file = ClockFile::create(path).expect("the file is made");
    std::fs::write(dir.path().join("clock-ack-41"), "soon").expect("the file is written");

    assert_eq!(file.acknowledged(41), None);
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
        file.acknowledge(41, Duration::MAX),
        Err(ClockFileError::Overflow)
    );
}
