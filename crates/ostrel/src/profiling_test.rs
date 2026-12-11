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

    /// A fixed amount of copying, a few seconds of CPU: with libc blocked almost every sample of it is dropped, so
    /// no count of samples can be waited for.
    #[inline(never)]
    fn copy_a_fixed_amount(profiler: &Profiler) -> String {
        let from = vec![7u8; 1 << 20];
        let mut to = vec![0u8; 1 << 20];
        for _ in 0..100_000 {
            to.copy_from_slice(std::hint::black_box(&from));
            std::hint::black_box(&mut to);
        }
        profiler.folded().unwrap()
    }

    /// A sample whose leaf is libc names no frame of its own (libc's copy routine has no symbol the profiler
    /// resolves), so the frame under `copy_from_slice` is the profiler's own handler.
    fn is_a_sample_inside_a_copy(line: &str) -> bool {
        const COPYING: &str =
            "ostrel::profiling::profiling_test::sampling::copy_until_a_sample_is_inside_libc";
        let stack = line.rsplit_once(' ').map_or("", |(stack, _)| stack);
        let frames: Vec<&str> = stack.split(';').collect();
        frames
            .iter()
            .position(|frame| *frame == COPYING)
            .is_some_and(|at| {
                frames.get(at + 1) == Some(&"<[u8]>::copy_from_slice")
                    && frames
                        .get(at + 2)
                        .is_some_and(|below| below.starts_with("<pprof::backtrace"))
            })
    }

    const COPYING: &str = "ostrel::profiling::profiling_test::sampling::copy_for_samples";
    const COPYING_FIXED: &str = "ostrel::profiling::profiling_test::sampling::copy_a_fixed_amount";

    /// Copies a megabyte over and over until the profiler holds `wanted` samples of this function itself (not of
    /// reading the profile), and returns the folded profile.
    #[inline(never)]
    fn copy_for_samples(profiler: &Profiler, wanted: u64) -> String {
        let give_up = std::time::Instant::now() + std::time::Duration::from_secs(120);
        let from = vec![7u8; 1 << 20];
        let mut to = vec![0u8; 1 << 20];
        loop {
            for _ in 0..2_000 {
                to.copy_from_slice(std::hint::black_box(&from));
                std::hint::black_box(&mut to);
            }
            let text = profiler.folded().unwrap();
            let own: u64 = text
                .lines()
                .filter(|line| line.contains(COPYING) && !line.contains("Profiler>::folded"))
                .filter_map(|line| line.rsplit_once(' ')?.1.parse::<u64>().ok())
                .sum();
            if own >= wanted {
                return text;
            }
            assert!(
                std::time::Instant::now() < give_up,
                "{own} samples of {wanted} within two minutes of CPU"
            );
        }
    }

    /// A sample whose leaf is libc names no frame of its own (libc's copy routine has no symbol the profiler
    /// resolves), so the frame under `copy_from_slice` is the profiler's own handler.
    fn samples_inside_a_copy(text: &str) -> u64 {
        text.lines()
            .filter_map(|line| {
                let (stack, count) = line.rsplit_once(' ')?;
                let frames: Vec<&str> = stack.split(';').collect();
                let at = frames
                    .iter()
                    .position(|frame| *frame == COPYING || *frame == COPYING_FIXED)?;
                (frames.get(at + 1) == Some(&"<[u8]>::copy_from_slice")
                    && frames
                        .get(at + 2)
                        .is_some_and(|below| below.starts_with("<pprof::backtrace")))
                .then(|| count.parse::<u64>().ok())?
            })
            .sum()
    }

    fn unique_path() -> PathBuf {
        std::env::temp_dir().join(format!("ostrel-sampling-{}.folded", uuid::Uuid::now_v7()))
    }

    #[test]
    fn a_sample_taken_inside_libc_is_kept() {
        let profiler = Profiler::start(unique_path()).unwrap();

        let text = copy_for_samples(&profiler, 300);

        assert_ne!(
            samples_inside_a_copy(&text),
            0,
            "no sample inside libc's copy"
        );
    }

    #[test]
    fn a_library_named_to_the_profiler_is_blocked_so_no_sample_lands_inside_it() {
        let profiler = Profiler::start_blocking(unique_path(), &["libc"]).unwrap();

        let text = copy_a_fixed_amount(&profiler);

        assert_eq!(
            samples_inside_a_copy(&text),
            0,
            "samples inside libc's copy were kept"
        );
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
