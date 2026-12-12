use std::ffi::OsString;
use std::path::PathBuf;

use super::*;

fn stack(thread: &str, frames: &[&str], samples: u64) -> Stack {
    Stack {
        thread: thread.to_owned(),
        frames: frames.iter().map(|frame| (*frame).to_owned()).collect(),
        samples,
    }
}

#[test]
fn no_variable_asks_for_no_profile_whether_or_not_the_binary_can_profile() {
    assert_eq!(request(None, true), Ok(None));
    assert_eq!(request(None, false), Ok(None));
}

#[test]
fn a_variable_in_a_binary_that_can_profile_names_the_file_to_write() {
    assert_eq!(
        request(Some(OsString::from("/out/node.folded")), true),
        Ok(Some(PathBuf::from("/out/node.folded")))
    );
}

#[test]
fn a_variable_in_a_binary_built_without_profiling_is_refused_naming_the_variable_and_the_path() {
    let refused = request(Some(OsString::from("/out/node.folded")), false).unwrap_err();

    assert_eq!(
        refused,
        RequestError::NotBuilt {
            path: PathBuf::from("/out/node.folded")
        }
    );
    assert_eq!(
        refused.to_string(),
        "OSTREL_PROFILE_OUTPUT is set to \"/out/node.folded\" but this binary was built without \
         the `profiling` feature, so it would write no profile: unset it or build with `--features profiling`"
    );
}

#[test]
fn an_empty_variable_names_no_file_and_is_refused_in_both_builds() {
    assert_eq!(
        request(Some(OsString::new()), true),
        Err(RequestError::Empty)
    );
    assert_eq!(
        request(Some(OsString::new()), false),
        Err(RequestError::Empty)
    );
    assert_eq!(
        RequestError::Empty.to_string(),
        "OSTREL_PROFILE_OUTPUT is set to the empty string, which names no file"
    );
}

#[test]
fn no_stack_renders_no_text() {
    assert_eq!(folded(Vec::new()), "");
}

#[test]
fn one_stack_renders_the_thread_then_the_frames_root_first_then_its_samples() {
    let text = folded(vec![stack("worker", &["main", "serve", "claim"], 7)]);

    assert_eq!(text, "worker;main;serve;claim 7\n");
}

#[test]
fn stacks_that_are_equal_are_one_line_with_their_samples_added() {
    let text = folded(vec![
        stack("worker", &["main", "claim"], 3),
        stack("worker", &["main", "claim"], 4),
    ]);

    assert_eq!(text, "worker;main;claim 7\n");
}

#[test]
fn the_same_frames_on_two_threads_are_two_lines() {
    let text = folded(vec![stack("b", &["main"], 1), stack("a", &["main"], 2)]);

    assert_eq!(text, "a;main 2\nb;main 1\n");
}

#[test]
fn lines_are_sorted_so_that_two_profiles_of_the_same_samples_are_the_same_file() {
    let one = folded(vec![
        stack("t", &["z"], 1),
        stack("t", &["a"], 1),
        stack("t", &["m"], 1),
    ]);
    let other = folded(vec![
        stack("t", &["m"], 1),
        stack("t", &["z"], 1),
        stack("t", &["a"], 1),
    ]);

    assert_eq!(one, "t;a 1\nt;m 1\nt;z 1\n");
    assert_eq!(one, other);
}

#[test]
fn a_semicolon_or_a_line_break_inside_a_name_cannot_split_a_line() {
    let text = folded(vec![stack(
        "t",
        &["core::array::<impl [u8; 4]>::map", "two\nlines"],
        1,
    )]);

    assert_eq!(text, "t;core::array::<impl [u8, 4]>::map;two lines 1\n");
}

#[test]
fn a_profile_is_written_to_the_file_named() {
    let directory = std::env::temp_dir().join(format!("ostrel-profiling-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("node.folded");

    write(&path, "t;main 1\n").unwrap();

    assert_eq!(std::fs::read_to_string(&path).unwrap(), "t;main 1\n");
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn a_profile_that_cannot_be_written_fails_naming_the_path() {
    let path = std::env::temp_dir()
        .join(format!("ostrel-profiling-{}", uuid::Uuid::now_v7()))
        .join("missing")
        .join("node.folded");

    let failed = write(&path, "t;main 1\n").unwrap_err();

    assert!(
        matches!(&failed, ProfileError::Write { path: named, .. } if *named == path),
        "{failed:?}"
    );
    assert!(
        failed.to_string().starts_with(&format!(
            "the profile cannot be written to {}: ",
            path.display()
        )),
        "{failed}"
    );
}

#[cfg(feature = "profiling")]
mod sampling {
    use super::*;

    #[inline(never)]
    fn spin_until_a_sample_names_this_function(profiler: &Profiler) {
        let give_up = std::time::Instant::now() + std::time::Duration::from_secs(120);
        let mut counter: u64 = 0;
        while !profiler
            .folded()
            .unwrap()
            .contains("spin_until_a_sample_names_this_function")
        {
            assert!(
                std::time::Instant::now() < give_up,
                "no sample named the spinning function within two minutes of CPU"
            );
            for _ in 0..1_000_000 {
                counter = std::hint::black_box(counter.wrapping_add(1));
            }
        }
        assert_ne!(counter, 0);
    }

    const LOOKING: &str = "ostrel::profiling::profiling_test::sampling::look_up_the_environment";

    /// Looks a variable up in the environment `rounds` times: libc's `getenv` does the work, and a stack that holds
    /// a `getenv` frame under this function is a sample taken inside libc, which no Rust code of this function
    /// can produce.
    #[inline(never)]
    fn look_up_the_environment(rounds: u64) -> u64 {
        let mut found = 0;
        for _ in 0..rounds {
            found += u64::from(
                std::hint::black_box(std::env::var_os("OSTREL_PROFILING_TEST_NEVER_SET")).is_some(),
            );
        }
        found
    }

    fn samples_inside_getenv(text: &str) -> u64 {
        text.lines()
            .filter_map(|line| {
                let (stack, count) = line.rsplit_once(' ')?;
                let frames: Vec<&str> = stack.split(';').collect();
                let at = frames.iter().position(|frame| *frame == LOOKING)?;
                frames[at..]
                    .contains(&"getenv")
                    .then(|| count.parse::<u64>().ok())?
            })
            .sum()
    }

    /// Looks the variable up until the profiler holds a sample inside `getenv`.
    fn look_up_until_a_sample_is_inside_libc(profiler: &Profiler) {
        let give_up = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while samples_inside_getenv(&profiler.folded().unwrap()) == 0 {
            assert!(
                std::time::Instant::now() < give_up,
                "no sample inside libc's getenv within two minutes of CPU"
            );
            assert_eq!(look_up_the_environment(5_000_000), 0);
        }
    }

    fn unique_path() -> PathBuf {
        std::env::temp_dir().join(format!("ostrel-sampling-{}.folded", uuid::Uuid::now_v7()))
    }

    #[test]
    fn a_sample_taken_inside_libc_is_kept() {
        let profiler = Profiler::start(unique_path()).unwrap();

        look_up_until_a_sample_is_inside_libc(&profiler);
    }

    #[test]
    fn a_library_named_to_the_profiler_is_blocked_so_no_sample_lands_inside_it() {
        let profiler = Profiler::start_blocking(unique_path(), &["libc"]).unwrap();

        assert_eq!(look_up_the_environment(100_000_000), 0);

        let text = profiler.folded().unwrap();
        assert!(
            text.lines().any(|line| line.contains(LOOKING)),
            "the lookups left no sample at all: {text}"
        );
        assert_eq!(samples_inside_getenv(&text), 0);
    }

    #[test]
    fn a_started_profiler_is_given_exactly_the_blocked_libraries() {
        let profiler = Profiler::start(unique_path()).unwrap();

        assert_eq!(profiler.blocked, BLOCKED_LIBRARIES);
    }

    #[test]
    fn the_unwinder_the_vdso_and_pthread_are_blocked_and_libc_is_not() {
        assert_eq!(BLOCKED_LIBRARIES, ["libgcc", "pthread", "vdso"]);
    }

    #[test]
    fn a_profiler_started_on_a_path_writes_the_stacks_it_sampled_when_it_finishes() {
        let directory =
            std::env::temp_dir().join(format!("ostrel-profiling-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("node.folded");
        let profiler = Profiler::start(path.clone()).unwrap();

        spin_until_a_sample_names_this_function(&profiler);
        profiler.finish().unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.lines()
                .any(|line| line.contains("spin_until_a_sample_names_this_function")),
            "{text}"
        );
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
