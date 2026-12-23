use std::cell::RefCell;
use std::ffi::OsString;
use std::path::PathBuf;

use anyhow::anyhow;
use serde_json::json;

use super::*;

const RULES: &str = r#"
[layers.domain]
description = "Gateway logic"

[crates.ostrel-backend]
layer = "domain"

[crates.ostrel-core]
layer = "domain"
"#;

const RULES_PATH: &str = "/repo/docs/architecture/dependency-rules.toml";

fn metadata(core_dependencies: &[&str]) -> String {
    let dependencies: Vec<_> = core_dependencies
        .iter()
        .map(|name| json!({ "name": name, "kind": null }))
        .collect();
    json!({
        "workspace_root": "/repo",
        "packages": [
            { "name": "ostrel-core", "dependencies": dependencies },
            { "name": "ostrel-backend", "dependencies": [] }
        ]
    })
    .to_string()
}

fn clean_report() -> Report {
    arch(&metadata(&[]), |_| Ok(RULES.to_owned())).unwrap()
}

fn report_with_violation() -> Report {
    arch(&metadata(&["ostrel-backend"]), |_| Ok(RULES.to_owned())).unwrap()
}

fn args(words: &[&str]) -> impl Iterator<Item = String> {
    words
        .iter()
        .map(|word| (*word).to_owned())
        .collect::<Vec<_>>()
        .into_iter()
}

fn shell(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    command
}

struct Closed;

impl Write for Closed {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe closed"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe closed"))
    }
}

struct Finished {
    code: ExitCode,
    stdout: String,
    stderr: String,
}

fn finish_into_buffers(outcome: anyhow::Result<impl Outcome>) -> Finished {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = finish(outcome, &mut stdout, &mut stderr);
    Finished {
        code,
        stdout: String::from_utf8(stdout).unwrap(),
        stderr: String::from_utf8(stderr).unwrap(),
    }
}

#[test]
fn arch_is_a_task() {
    assert_eq!(Task::parse(args(&["arch"])), Ok(Task::Arch));
}

#[test]
fn links_is_a_task() {
    assert_eq!(Task::parse(args(&["links"])), Ok(Task::Links));
}

#[test]
fn arguments_after_the_links_task_are_a_usage_error() {
    assert_eq!(Task::parse(args(&["links", "--fix"])), Err(UsageError));
}

#[test]
fn no_task_is_a_usage_error() {
    assert_eq!(Task::parse(args(&[])), Err(UsageError));
}

#[test]
fn unknown_task_is_a_usage_error() {
    assert_eq!(Task::parse(args(&["lint"])), Err(UsageError));
}

#[test]
fn arguments_after_the_task_are_a_usage_error() {
    assert_eq!(Task::parse(args(&["arch", "--fix"])), Err(UsageError));
}

#[test]
fn usage_error_shows_the_usage() {
    assert_eq!(
        UsageError.to_string(),
        "usage: cargo xtask <arch|links|account-guard|skills>"
    );
}

#[test]
fn arch_reads_the_rules_file_at_the_workspace_root() {
    let requested = RefCell::new(None);

    arch(&metadata(&[]), |path| {
        requested.replace(Some(path.to_owned()));
        Ok(RULES.to_owned())
    })
    .unwrap();

    assert_eq!(requested.into_inner(), Some(PathBuf::from(RULES_PATH)));
}

#[test]
fn arch_reports_a_workspace_that_follows_the_rules_as_clean() {
    assert_eq!(
        clean_report().to_string(),
        "architecture: OK (2 crates checked)"
    );
}

#[test]
fn arch_reports_each_violation() {
    assert_eq!(
        report_with_violation().to_string(),
        "ostrel-core → ostrel-backend (normal): not in may_depend_on\narchitecture: 1 violation"
    );
}

#[test]
fn arch_rejects_malformed_metadata() {
    let error = arch("", |_| Ok(RULES.to_owned())).unwrap_err();

    assert_eq!(
        format!("{error:#}"),
        "cannot read cargo metadata output: EOF while parsing a value at line 1 column 0"
    );
}

#[test]
fn arch_names_the_rules_file_it_cannot_read() {
    let error = arch(&metadata(&[]), |_| {
        Err(io::Error::new(io::ErrorKind::NotFound, "no such file"))
    })
    .unwrap_err();

    assert_eq!(
        format!("{error:#}"),
        format!("cannot read {RULES_PATH}: no such file")
    );
}

#[test]
fn arch_names_the_rules_file_that_is_not_toml() {
    let error = arch(&metadata(&[]), |_| Ok("[crates.ostrel-core\n".to_owned())).unwrap_err();

    assert_eq!(
        format!("{error:#}"),
        format!(
            "in {RULES_PATH}: malformed dependency rules: TOML parse error at line 1, column 20\n  |\n1 | [crates.ostrel-core\n  |                    ^\nunclosed table, expected `]`\n"
        )
    );
}

#[test]
fn arch_names_the_rules_file_that_is_invalid() {
    let error = arch(&metadata(&[]), |_| {
        Ok("[layers.domain]\ndescription = \" \"\n[crates]\n".to_owned())
    })
    .unwrap_err();

    assert_eq!(
        format!("{error:#}"),
        format!("in {RULES_PATH}: layer domain needs a non-empty description")
    );
}

#[test]
fn cargo_metadata_command_asks_for_workspace_members_only() {
    let command = cargo_metadata_command(OsString::from("/toolchain/bin/cargo"));

    assert_eq!(command.get_program(), "/toolchain/bin/cargo");
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        ["metadata", "--format-version", "1", "--no-deps"]
    );
}

#[test]
fn cargo_metadata_returns_what_cargo_prints() {
    assert_eq!(run_cargo_metadata(shell("printf '{}'")).unwrap(), "{}");
}

#[test]
fn cargo_metadata_that_cannot_start_fails() {
    let error = run_cargo_metadata(Command::new("/nonexistent/cargo")).unwrap_err();

    assert_eq!(
        format!("{error:#}"),
        "cannot run cargo metadata: No such file or directory (os error 2)"
    );
}

#[test]
fn cargo_metadata_that_exits_unsuccessfully_fails_with_its_trimmed_stderr() {
    let error =
        run_cargo_metadata(shell("echo '  no workspace here  ' >&2; exit 101")).unwrap_err();

    assert_eq!(
        format!("{error:#}"),
        "cargo metadata failed: no workspace here"
    );
}

#[test]
fn cargo_metadata_that_prints_invalid_utf8_fails() {
    let error = run_cargo_metadata(shell("printf '\\377'")).unwrap_err();

    assert_eq!(
        format!("{error:#}"),
        "cargo metadata printed invalid UTF-8: invalid utf-8 sequence of 1 bytes from index 0"
    );
}

#[test]
fn finish_prints_a_clean_report_to_stdout_and_succeeds() {
    let finished = finish_into_buffers(Ok(clean_report()));

    assert_eq!(finished.code, ExitCode::SUCCESS);
    assert_eq!(finished.stdout, "architecture: OK (2 crates checked)\n");
    assert_eq!(finished.stderr, "");
}

#[test]
fn finish_prints_violations_to_stderr_and_fails() {
    let finished = finish_into_buffers(Ok(report_with_violation()));

    assert_eq!(finished.code, ExitCode::FAILURE);
    assert_eq!(finished.stdout, "");
    assert_eq!(
        finished.stderr,
        "ostrel-core → ostrel-backend (normal): not in may_depend_on\narchitecture: 1 violation\n"
    );
}

#[test]
fn finish_prints_an_error_with_its_causes_to_stderr_and_fails() {
    let finished = finish_into_buffers(Err::<Report, _>(anyhow!("root cause").context("outer")));

    assert_eq!(finished.code, ExitCode::FAILURE);
    assert_eq!(finished.stdout, "");
    assert_eq!(finished.stderr, "error: outer: root cause\n");
}

#[test]
fn finish_fails_when_the_clean_report_cannot_be_printed() {
    let mut stderr = Vec::new();

    let code = finish(Ok(clean_report()), &mut Closed, &mut stderr);

    assert_eq!(code, ExitCode::FAILURE);
    assert_eq!(String::from_utf8(stderr).unwrap(), "error: pipe closed\n");
}

#[test]
fn finish_fails_when_the_failure_cannot_be_printed() {
    let code = finish(
        Err::<Report, _>(anyhow!("root cause")),
        &mut Vec::new(),
        &mut Closed,
    );

    assert_eq!(code, ExitCode::FAILURE);
}

#[test]
fn links_task_reports_a_tree_whose_links_all_resolve_as_clean() {
    let report = links_task(&tree(
        "clean",
        &[
            ("README.md", "[d](docs/a.md)"),
            ("docs/a.md", "# A\n[up](../README.md)"),
        ],
    ))
    .unwrap();

    assert!(report.is_ok(), "{report}");
}

#[test]
fn links_task_reports_a_broken_link_of_the_tree() {
    let report = links_task(&tree("broken", &[("README.md", "[d](docs/gone.md)")])).unwrap();

    assert!(!report.is_ok());
    assert!(
        report
            .to_string()
            .starts_with("README.md:1: docs/gone.md: no such file")
    );
}

#[test]
fn links_task_resolves_a_link_to_a_file_that_is_not_markdown_through_the_tree() {
    let files = [("README.md", "[c](crates/x/src/lib.rs) [d](crates/x/)")];
    let root = tree("not-markdown", &files);
    fs::create_dir_all(root.join("crates/x/src")).unwrap();
    fs::write(root.join("crates/x/src/lib.rs"), "").unwrap();

    assert!(links_task(&root).unwrap().is_ok());
}

#[test]
fn links_task_does_not_resolve_a_link_into_what_a_build_or_a_tool_left_behind() {
    let root = tree(
        "left-behind",
        &[(
            "README.md",
            "[t](target/debug/x.txt) [l](lcov.info) [n](sdks/ts/node_modules/p/i.js) [ok](crates/x/lib.rs)",
        )],
    );
    for left in [
        "target/debug/x.txt",
        "lcov.info",
        "sdks/ts/node_modules/p/i.js",
        "crates/x/lib.rs",
    ] {
        fs::create_dir_all(root.join(left).parent().unwrap()).unwrap();
        fs::write(root.join(left), "").unwrap();
    }

    let report = links_task(&root).unwrap();

    let broken: Vec<_> = report
        .violations
        .iter()
        .map(|v| v.target.as_str())
        .collect();
    assert_eq!(
        broken,
        [
            "target/debug/x.txt",
            "lcov.info",
            "sdks/ts/node_modules/p/i.js"
        ]
    );
}

#[test]
fn links_task_fails_for_a_root_it_cannot_read() {
    let root = env::temp_dir().join(format!("xtask-main-{}-absent", std::process::id()));

    assert!(links_task(&root).is_err());
}

#[test]
fn finish_prints_a_clean_links_report_to_stdout_and_a_broken_one_to_stderr() {
    let clean = links_task(&tree("finish-clean", &[("a.md", "# A")])).unwrap();
    let broken = links_task(&tree("finish-broken", &[("a.md", "[g](gone.md)")])).unwrap();

    let ok = finish_into_buffers(Ok(clean));
    let failed = finish_into_buffers(Ok(broken));

    assert_eq!(
        (ok.code, failed.code),
        (ExitCode::SUCCESS, ExitCode::FAILURE)
    );
    assert_eq!(
        ok.stdout,
        "1 Markdown file, 0 intra-repository links: every one resolves\n"
    );
    assert!(failed.stderr.starts_with("a.md:1: gone.md: no such file\n"));
}

fn tree(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = env::temp_dir().join(format!("xtask-main-{}-{name}", std::process::id()));
    drop(fs::remove_dir_all(&root));
    for (file, text) in files {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    root
}

#[test]
fn the_skills_task_is_parsed() {
    assert_eq!(Task::parse(args(&["skills"])), Ok(Task::Skills));
}

#[test]
fn arguments_after_the_skills_task_are_a_usage_error() {
    assert_eq!(Task::parse(args(&["skills", "--fix"])), Err(UsageError));
}

#[test]
fn the_account_guard_task_is_parsed() {
    assert_eq!(
        Task::parse(args(&["account-guard"])),
        Ok(Task::AccountGuard)
    );
}

#[test]
fn arguments_after_the_account_guard_task_are_a_usage_error() {
    assert_eq!(
        Task::parse(args(&["account-guard", "--fix"])),
        Err(UsageError)
    );
}

fn guarded_tree(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let mut with_gitignore = files.to_vec();
    let ignores = [
        "*.tfvars",
        "*.auto.tfvars",
        "backend.hcl",
        ".terraform/",
        "*.tfstate",
        "*.tfstate.*",
        ".terraform.lock.hcl",
        "crash.log",
        "deploy/bench/aws/ssh_config",
        "deploy/bench/aws/.envrc",
        "/bench-results/",
        "*.tfvars.json",
        "*.tfplan",
        "tfplan",
        "mutants.out/",
    ]
    .join("\n");
    with_gitignore.push((".gitignore", &ignores));
    tree(&format!("guard-{name}"), &with_gitignore)
}

fn git_lists(listing: &'static [u8]) -> impl FnOnce(&Path) -> io::Result<Vec<u8>> {
    move |_| Ok(listing.to_vec())
}

fn no_index() -> impl FnOnce(&Path) -> io::Result<BTreeMap<PathBuf, Vec<u8>>> {
    |_| Ok(BTreeMap::new())
}

fn git_fails(_: &Path) -> io::Result<Vec<u8>> {
    Err(io::Error::other("git ls-files failed: boom"))
}

#[test]
fn account_guard_task_reports_what_git_lists_as_clean_and_says_so() {
    let root = Scratch(guarded_tree("clean", &[("README.md", "nothing")]));

    let report = account_guard_task(
        &root,
        git_lists(b".gitignore\0README.md\0"),
        no_index(),
        false,
    )
    .unwrap();

    assert!(report.is_ok(), "{report}");
    assert_eq!(
        report.to_string(),
        "2 files scanned, as listed by git: none identifies an AWS account"
    );
}

#[test]
fn account_guard_task_reports_a_violation_of_a_listed_file() {
    let text = format!("account {}", "4".repeat(12));
    let root = Scratch(guarded_tree("bad", &[("README.md", &text)]));

    let report = account_guard_task(
        &root,
        git_lists(b".gitignore\0README.md\0"),
        no_index(),
        false,
    )
    .unwrap();

    assert!(!report.is_ok());
    assert!(
        report
            .to_string()
            .starts_with("README.md:1: a 12-digit number")
    );
}

#[test]
fn account_guard_task_walks_the_tree_where_git_cannot_be_asked() {
    let root = Scratch(guarded_tree("walk", &[("README.md", "nothing")]));

    let report = account_guard_task(&root, git_fails, no_index(), false).unwrap();

    assert!(report.is_ok(), "{report}");
    assert_eq!(
        report.source,
        Some(account_guard::Source::Tree {
            why: "git ls-files failed: boom".to_owned()
        })
    );
}

#[test]
fn account_guard_task_fails_in_ci_where_git_cannot_be_asked() {
    let root = Scratch(guarded_tree("ci", &[("README.md", "nothing")]));

    let error = account_guard_task(&root, git_fails, no_index(), true).unwrap_err();

    assert_eq!(
        format!("{error:#}"),
        format!(
            "cannot list the files under {}: git is required here (CI) and cannot be asked: git ls-files failed: boom",
            root.display()
        )
    );
}

#[test]
fn git_ls_files_of_a_directory_that_is_not_there_fails() {
    let root = tree("guard-no-git", &[]).join("absent");

    assert!(git_ls_files(&root).is_err());
}

/// A directory that is removed when the test ends, however it ends.
struct Scratch(PathBuf);

impl std::ops::Deref for Scratch {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.0));
    }
}

fn git(root: &Path, args: &[&str]) {
    let status = git_command(root).args(args).status().unwrap();
    assert!(
        status.success(),
        "git {args:?} failed in {}",
        root.display()
    );
}

fn listed(listing: &[u8]) -> Vec<String> {
    let mut paths: Vec<String> = listing
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect();
    paths.sort();
    paths
}

fn repository(name: &str, files: &[(&str, &str)]) -> Scratch {
    let root = Scratch(guarded_tree(name, files));
    git(&root, &["init", "--quiet"]);
    root
}

#[test]
fn git_ls_files_lists_what_is_staged_and_what_is_not_yet_but_never_what_is_ignored() {
    let root = Scratch(tree(
        "guard-git-listing",
        &[
            (".gitignore", "ignored.txt\n"),
            ("staged.txt", "s"),
            ("deep/new.txt", "n"),
            ("ignored.txt", "i"),
        ],
    ));
    git(&root, &["init", "--quiet"]);
    git(&root, &["add", ".gitignore", "staged.txt"]);

    let listing = git_ls_files(&root).unwrap();

    assert_eq!(
        listed(&listing),
        [".gitignore", "deep/new.txt", "staged.txt"]
    );
}

#[test]
fn account_guard_task_reports_a_file_that_is_not_yet_staged_and_not_an_ignored_one_through_git() {
    let held = format!("role_arn = \"arn:aws:iam::{}:role/x\"", "4".repeat(12));
    let root = repository(
        "git-unstaged",
        &[("unstaged.tf", &held), ("backend.hcl", &held)],
    );
    git(&root, &["add", ".gitignore"]);

    let report = account_guard_task(&root, git_ls_files, git_index_edits, true).unwrap();

    assert_eq!(
        report.to_string(),
        "unstaged.tf:1: an ARN with an account id\n1 violation in 2 files scanned"
    );
}

#[test]
fn an_id_that_is_staged_and_then_edited_out_of_the_working_copy_is_still_reported() {
    let held = format!("account = \"{}\"\n", "4".repeat(12));
    let root = repository("git-staged-then-edited", &[("a.tf", &held)]);
    git(&root, &["add", ".gitignore", "a.tf"]);
    fs::write(root.join("a.tf"), "account = var.account\n").unwrap();

    let report = account_guard_task(&root, git_ls_files, git_index_edits, true).unwrap();

    assert_eq!(
        report.to_string(),
        "a.tf (as staged):1: a 12-digit number beside an AWS account marker\n1 violation in 2 files scanned"
    );
}

#[test]
fn a_file_staged_and_then_deleted_from_the_working_copy_is_scanned_as_staged() {
    let held = format!("account = \"{}\"\n", "4".repeat(12));
    let root = repository("git-staged-then-deleted", &[("gone.tf", &held)]);
    git(&root, &["add", ".gitignore", "gone.tf"]);
    fs::remove_file(root.join("gone.tf")).unwrap();

    let report = account_guard_task(&root, git_ls_files, git_index_edits, true).unwrap();

    assert_eq!(
        report.to_string(),
        "gone.tf (as staged):1: a 12-digit number beside an AWS account marker\n1 violation in 1 file scanned"
    );
}

#[test]
fn a_file_whose_working_copy_still_matches_the_index_is_not_read_twice() {
    let held = format!("account = \"{}\"\n", "4".repeat(12));
    let root = repository("git-unchanged", &[("a.tf", &held)]);
    git(&root, &["add", ".gitignore", "a.tf"]);

    let edits = git_index_edits(&root).unwrap();
    let report = account_guard_task(&root, git_ls_files, git_index_edits, true).unwrap();

    assert_eq!(edits, BTreeMap::new());
    assert_eq!(
        report.to_string(),
        "a.tf:1: a 12-digit number beside an AWS account marker\n1 violation in 2 files scanned"
    );
}

#[test]
fn git_index_edits_of_a_directory_that_is_not_a_repository_fails() {
    let root = Scratch(tree("guard-index-no-git", &[("a.txt", "a")]));

    let error = git_index_edits(&root).unwrap_err();

    assert!(
        error.to_string().starts_with("git diff failed: "),
        "{error}"
    );
}

#[test]
fn git_is_run_without_the_configuration_of_the_machine_it_runs_on() {
    let root = Path::new("/the/repository");

    let command = git_command(root);

    let args: Vec<_> = command.get_args().collect();
    assert_eq!(
        args,
        [
            "-C",
            "/the/repository",
            "-c",
            "safe.directory=/the/repository",
            "-c",
            "core.excludesFile=/dev/null",
        ]
    );
    let envs: BTreeMap<_, _> = command
        .get_envs()
        .map(|(key, value)| (key.to_owned(), value.map(ToOwned::to_owned)))
        .collect();
    assert_eq!(
        envs,
        BTreeMap::from([
            (
                OsString::from("GIT_CONFIG_GLOBAL"),
                Some(OsString::from("/dev/null"))
            ),
            (
                OsString::from("GIT_CONFIG_SYSTEM"),
                Some(OsString::from("/dev/null"))
            ),
        ])
    );
}

#[test]
fn a_users_own_ignore_file_does_not_hide_a_file_from_the_listing() {
    let root = repository("git-user-excludes", &[("hidden.tf", "x"), ("seen.tf", "x")]);
    let xdg = Scratch(tree("guard-user-config", &[("git/ignore", "hidden.tf\n")]));

    let output = ls_files_command(&root)
        .env("XDG_CONFIG_HOME", &*xdg)
        .output()
        .unwrap();

    assert!(output.status.success());
    assert_eq!(
        listed(&output.stdout),
        [".gitignore", "hidden.tf", "seen.tf"]
    );
}
