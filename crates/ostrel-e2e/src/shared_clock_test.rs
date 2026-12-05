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
fn an_advance_moves_every_clock_that_reads_the_file_by_that_much() {
    let (_dir, path) = path();
    let file = ClockFile::create(path.clone()).expect("the file is made");
    let (one, other) = (FileClock::new(path.clone()), FileClock::new(path));

    let before = SystemClock.now();
    file.advance(HALF_AN_HOUR).expect("the file is written");
    let readings = [one.now(), other.now()];
    let after = SystemClock.now();

    for read in readings {
        assert!(
            micros(read) >= micros(before) + 1_800_000_000
                && micros(read) <= micros(after) + 1_800_000_000,
            "{read:?}"
        );
    }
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
fn a_clock_never_goes_back_when_the_file_does() {
    let (_dir, path) = path();
    let file = ClockFile::create(path.clone()).expect("the file is made");
    let clock = FileClock::new(path.clone());
    file.advance(HALF_AN_HOUR).expect("the file is written");
    let first = clock.now();

    std::fs::write(&path, "5000000").expect("the file is written by hand");
    let second = clock.now();

    assert!(micros(second) >= micros(first), "{first:?} then {second:?}");
}

#[test]
fn a_file_that_holds_no_number_keeps_the_offset_the_clock_last_read() {
    let (_dir, path) = path();
    let file = ClockFile::create(path.clone()).expect("the file is made");
    let clock = FileClock::new(path.clone());
    file.advance(HALF_AN_HOUR).expect("the file is written");
    let first = clock.now();

    std::fs::write(&path, "not a number").expect("the file is written by hand");
    let before = SystemClock.now();
    let second = clock.now();

    assert!(micros(second) >= micros(first), "{first:?} then {second:?}");
    assert!(
        micros(second) >= micros(before) + 1_800_000_000,
        "{second:?}"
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
