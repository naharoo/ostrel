use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn xtask(args: &[&str]) -> io::Result<Output> {
    xtask_in(args, Path::new(env!("CARGO_MANIFEST_DIR")))
}

fn xtask_in(args: &[&str], directory: &Path) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .current_dir(directory)
        .output()
}

fn repository(name: &str, files: &[(&str, &str)]) -> io::Result<PathBuf> {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("links-{name}"));
    match fs::remove_dir_all(&root) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        Ok(()) | Err(_) => {}
    }
    fs::create_dir_all(&root)?;
    fs::write(root.join("Cargo.toml"), "[workspace]\nmembers = []\n")?;
    for (file, text) in files {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap_or(&root))?;
        fs::write(path, text)?;
    }
    Ok(root)
}

#[test]
fn without_a_task_prints_the_usage_and_fails() {
    let output = xtask(&[]).unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "error: usage: cargo xtask <arch|links|account-guard|skills>\n"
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

#[test]
fn links_fails_naming_each_broken_link_of_the_repository_it_runs_in() {
    let root = repository(
        "broken",
        &[
            ("README.md", "[ok](docs/a.md)\n[bad](docs/gone.md)"),
            ("docs/a.md", "[bad](#nowhere)"),
        ],
    )
    .unwrap();

    let output = xtask_in(&["links"], &root).unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "README.md:2: docs/gone.md: no such file\n\
         docs/a.md:1: #nowhere: no heading of docs/a.md has the anchor #nowhere\n\
         2 of 3 intra-repository links do not resolve\n"
    );
}

#[test]
fn links_succeeds_when_every_link_of_the_repository_it_runs_in_resolves() {
    let root = repository(
        "clean",
        &[("README.md", "[ok](docs/a.md)"), ("docs/a.md", "# A")],
    )
    .unwrap();

    let output = xtask_in(&["links"], &root).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "2 Markdown files, 1 intra-repository link: every one resolves\n"
    );
}

/// Proves this checkout's Markdown, stray untracked files included, has no broken link and that the scanner still
/// reads thousands of links; it proves nothing about what git carries, which the unit tests of the rules do.
#[test]
fn links_resolves_every_link_of_this_checkout_and_still_reads_thousands() {
    let output = xtask(&["links"]).unwrap();

    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let counts: Vec<usize> = stdout
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|word| word.parse().ok())
        .collect();
    assert!(
        matches!(counts[..], [files, links] if files >= 800 && links >= 5000),
        "{stdout}"
    );
}

const SKILL: &str = "---\nname: ops\ndescription: Does a thing.\nlicense: Apache-2.0\nmetadata:\n  version: \"1.2.3\"\n---\n# Ops\n";

fn versioned_repository(name: &str, files: &[(&str, &str)]) -> io::Result<PathBuf> {
    let root = repository(name, files)?;
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = []\n\n[workspace.package]\nversion = \"1.2.3\"\n",
    )?;
    Ok(root)
}

#[test]
fn skills_fails_naming_each_violation_of_the_repository_it_runs_in() {
    let root = versioned_repository(
        "skills-broken",
        &[
            ("skills/ops/SKILL.md", &SKILL.replace("Apache-2.0", "MIT")),
            ("skills/README.md", "# Readme\n"),
        ],
    )
    .unwrap();

    let output = xtask_in(&["skills"], &root).unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "skills/README.md: is not a skill directory; only EVALS.md may sit directly under skills/\n\
         skills/ops/SKILL.md:4: license is `MIT`; it must be Apache-2.0\n\
         2 violations\n"
    );
}

#[test]
fn skills_succeeds_when_every_skill_of_the_repository_it_runs_in_holds_every_rule() {
    let root = versioned_repository("skills-clean", &[("skills/ops/SKILL.md", SKILL)]).unwrap();

    let output = xtask_in(&["skills"], &root).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "1 skill, 1 file: every rule holds at version 1.2.3\n"
    );
}

#[test]
fn skills_fails_where_the_repository_it_runs_in_has_no_skills_directory() {
    let root = versioned_repository("skills-absent", &[("README.md", "# R\n")]).unwrap();

    let output = xtask_in(&["skills"], &root).unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).starts_with("error: cannot read the skills under "),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Proves the skills this checkout ships hold every rule at the version this build of the workspace has.
#[test]
fn skills_holds_every_rule_for_the_skills_of_this_checkout() {
    let output = xtask(&["skills"]).unwrap();

    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.ends_with(&format!(
            " every rule holds at version {}\n",
            env!("CARGO_PKG_VERSION")
        )),
        "{stdout}"
    );
}
