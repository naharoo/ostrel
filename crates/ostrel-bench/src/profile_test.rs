use std::path::Path;

use super::*;

#[test]
fn a_run_writes_to_a_file_named_by_its_backend_benchmark_and_run() {
    assert_eq!(
        file_of(Path::new("/p"), "redis", "unary", 3),
        Path::new("/p/redis-unary-run3.folded")
    );
}

#[test]
fn two_runs_two_benchmarks_or_two_backends_never_share_a_file() {
    let directory = Path::new("/p");
    let files = [
        file_of(directory, "redis", "unary", 1),
        file_of(directory, "redis", "unary", 2),
        file_of(directory, "redis", "storm", 1),
        file_of(directory, "memory", "unary", 1),
    ];

    for (position, file) in files.iter().enumerate() {
        assert!(
            !files[position + 1..].contains(file),
            "{file:?} is named twice"
        );
    }
}
