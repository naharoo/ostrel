use std::io;
use std::process::{Command, Output};

fn xtask(args: &[&str]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
}

#[test]
fn without_a_task_prints_the_usage_and_fails() {
    let output = xtask(&[]).unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "error: usage: cargo xtask arch\n"
    );
}

#[test]
fn arch_checks_every_crate_of_this_repository() {
    let rules = include_str!("../../docs/architecture/dependency-rules.toml");
    let listed_crates = rules
        .lines()
        .filter(|line| line.starts_with("[crates."))
        .count();

    let output = xtask(&["arch"]).unwrap();

    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("architecture: OK ({listed_crates} crates checked)\n")
    );
    assert_eq!(output.status.code(), Some(0));
}
