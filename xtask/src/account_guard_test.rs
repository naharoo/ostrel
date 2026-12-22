use std::fs;

use super::*;

/// What the repository's `.gitignore` must carry, spelled out here so that dropping one from the check fails a test.
const REQUIRED_IGNORES: [&str; 11] = [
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
];

fn full_gitignore() -> String {
    REQUIRED_IGNORES.join("\n")
}

/// Twelve digits, built at run time so that this file holds none for the guard to find in itself.
fn twelve(digit: char) -> String {
    digit.to_string().repeat(12)
}

fn key(prefix: &str) -> String {
    format!("{prefix}{}", "Q7".repeat(8))
}

fn tree(files: &[(&str, &str)]) -> BTreeMap<PathBuf, String> {
    let mut tree: BTreeMap<PathBuf, String> = files
        .iter()
        .map(|(path, text)| (PathBuf::from(path), (*text).to_owned()))
        .collect();
    tree.entry(PathBuf::from(".gitignore"))
        .or_insert_with(full_gitignore);
    tree
}

fn found(files: &[(&str, &str)]) -> Vec<(String, Finding)> {
    check(&tree(files))
        .violations
        .into_iter()
        .map(|violation| (violation.file.display().to_string(), violation.finding))
        .collect()
}

fn on_line(path: &str, line: usize, finding: fn(usize) -> Finding) -> Vec<(String, Finding)> {
    vec![(path.to_owned(), finding(line))]
}

fn account_number(line: usize) -> Finding {
    Finding::AccountNumber { line }
}

fn arn(line: usize) -> Finding {
    Finding::Arn { line }
}

fn access_key_id(line: usize) -> Finding {
    Finding::AccessKeyId { line }
}

mod account_numbers {
    use super::*;

    #[test]
    fn a_twelve_digit_number_after_the_word_account_trips_the_guard() {
        let text = format!("account_id = \"{}\"\n", twelve('4'));

        assert_eq!(
            found(&[("a.tf", &text)]),
            on_line("a.tf", 1, account_number)
        );
    }

    #[test]
    fn a_twelve_digit_number_before_the_word_account_trips_the_guard() {
        let text = format!("# {} is the account we use\n", twelve('4'));

        assert_eq!(
            found(&[("a.md", &text)]),
            on_line("a.md", 1, account_number)
        );
    }

    #[test]
    fn the_marker_is_matched_without_regard_to_case() {
        let text = format!(
            "\"AccountId\": \"{}\"\nACCOUNT={}\n",
            twelve('4'),
            twelve('5')
        );

        assert_eq!(
            found(&[("a.json", &text)]),
            vec![
                ("a.json".to_owned(), account_number(1)),
                ("a.json".to_owned(), account_number(2)),
            ]
        );
    }

    #[test]
    fn a_twelve_digit_number_beside_an_arn_prefix_trips_the_guard() {
        let text = format!("see arn: {}\n", twelve('4'));

        assert_eq!(
            found(&[("a.md", &text)]),
            on_line("a.md", 1, account_number)
        );
    }

    #[test]
    fn a_twelve_digit_number_beside_the_amazonaws_domain_trips_the_guard() {
        let text = format!("{}.dkr.ecr.us-east-1.amazonaws.com/ostrel\n", twelve('4'));

        assert_eq!(
            found(&[("a.md", &text)]),
            on_line("a.md", 1, account_number)
        );
    }

    #[test]
    fn a_twelve_digit_number_that_is_not_beside_a_marker_does_not_trip_the_guard() {
        let text = format!(
            "let started_at_ms = {};\nlet delta = {};\n",
            twelve('4'),
            twelve('5')
        );

        assert_eq!(found(&[("a.rs", &text)]), vec![]);
    }

    #[test]
    fn a_marker_on_another_line_is_not_beside_the_number() {
        let text = format!("the account\n{}\n", twelve('4'));

        assert_eq!(found(&[("a.md", &text)]), vec![]);
    }

    #[test]
    fn a_marker_further_than_forty_characters_from_the_number_is_not_beside_it() {
        let gap = "x".repeat(41);
        let text = format!(
            "account {gap} {}\n{} {gap} account\n",
            twelve('4'),
            twelve('5')
        );

        assert_eq!(found(&[("a.md", &text)]), vec![]);
    }

    #[test]
    fn a_marker_exactly_forty_characters_from_the_number_is_beside_it() {
        let gap = " ".repeat(40);
        let text = format!("account{gap}{}\n", twelve('4'));

        assert_eq!(
            found(&[("a.md", &text)]),
            on_line("a.md", 1, account_number)
        );
    }

    #[test]
    fn a_number_of_eleven_or_thirteen_digits_is_not_an_account_number() {
        let text = format!("account {}\naccount {}\n", "4".repeat(11), "4".repeat(13));

        assert_eq!(found(&[("a.md", &text)]), vec![]);
    }

    #[test]
    fn twelve_digits_inside_a_longer_word_are_not_an_account_number() {
        let text = format!("account i-{0}ab and abc{0}\n", twelve('4'));

        assert_eq!(found(&[("a.md", &text)]), vec![]);
    }

    #[test]
    fn the_all_zero_and_the_documented_example_numbers_are_placeholders() {
        let text = format!("account {}\naccount 123456789012\n", twelve('0'));

        assert_eq!(found(&[("a.md", &text)]), vec![]);
    }

    #[test]
    fn a_placeholder_does_not_excuse_a_real_number_on_the_same_line() {
        let text = format!("account {} {}\n", twelve('0'), twelve('4'));

        assert_eq!(
            found(&[("a.md", &text)]),
            on_line("a.md", 1, account_number)
        );
    }
}

mod arns {
    use super::*;

    #[test]
    fn an_arn_with_an_account_field_trips_the_guard_once() {
        let text = format!("role = \"arn:aws:iam::{}:role/bench\"\n", twelve('4'));

        assert_eq!(found(&[("a.tf", &text)]), on_line("a.tf", 1, arn));
    }

    #[test]
    fn an_arn_of_another_partition_with_an_account_field_trips_the_guard() {
        let text = format!(
            "arn:aws-cn:kms:cn-north-1:{0}:key/k\narn:aws-us-gov:s3:::b arn:aws-us-gov:iam::{0}:root\n",
            twelve('4')
        );

        assert_eq!(
            found(&[("a.md", &text)]),
            vec![("a.md".to_owned(), arn(1)), ("a.md".to_owned(), arn(2))]
        );
    }

    #[test]
    fn an_arn_whose_account_field_is_empty_a_managed_name_or_a_template_does_not_trip_the_guard() {
        let text = [
            "arn:aws:s3:::bench-bucket",
            "arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore",
            "arn:aws:kms:eu-west-1:1:key/a",
            "\"arn:aws:iam::${data.aws_caller_identity.current.account_id}:role/x\"",
        ]
        .join("\n");

        assert_eq!(found(&[("a.tf", &text)]), vec![]);
    }

    #[test]
    fn an_arn_whose_account_field_is_a_placeholder_does_not_trip_the_guard() {
        let text = format!(
            "arn:aws:kms:fake:{}:key/k\narn:aws:kms:eu-west-1:123456789012:key/abc\n",
            twelve('0')
        );

        assert_eq!(found(&[("a.rs", &text)]), vec![]);
    }

    #[test]
    fn a_non_aws_arn_does_not_trip_the_guard() {
        let text = format!("arn:other:iam::{}:root\n", twelve('4'));

        assert_eq!(found(&[("a.md", &text)]), vec![]);
    }
}

mod access_keys {
    use super::*;

    #[test]
    fn a_long_term_access_key_id_trips_the_guard() {
        let text = format!("aws_access_key_id = {}\n", key("AKIA"));

        assert_eq!(
            found(&[("a.ini", &text)]),
            on_line("a.ini", 1, access_key_id)
        );
    }

    #[test]
    fn a_temporary_access_key_id_trips_the_guard() {
        let text = format!("\"{}\"\n", key("ASIA"));

        assert_eq!(
            found(&[("a.json", &text)]),
            on_line("a.json", 1, access_key_id)
        );
    }

    #[test]
    fn a_key_one_character_short_or_one_long_is_not_an_access_key_id() {
        let shorter = &key("AKIA")[..19];
        let longer = key("AKIA") + "Q";
        let text = format!("{shorter} \n{longer}\n");

        assert_eq!(found(&[("a.txt", &text)]), vec![]);
    }

    #[test]
    fn a_key_shaped_run_inside_a_longer_token_is_not_an_access_key_id() {
        let text = format!("x{}\n{}y\n", key("AKIA"), key("ASIA"));

        assert_eq!(found(&[("a.txt", &text)]), vec![]);
    }

    #[test]
    fn a_lowercase_key_is_not_an_access_key_id() {
        let text = key("akia").to_lowercase();

        assert_eq!(found(&[("a.txt", &text)]), vec![]);
    }

    #[test]
    fn the_documented_example_key_is_a_placeholder() {
        let text = "AKIAIOSFODNN7EXAMPLE\nASIAIOSFODNN7EXAMPLE\n";

        assert_eq!(found(&[("a.md", text)]), vec![]);
    }
}

mod forbidden_files {
    use super::*;

    fn trips(path: &str, kind: ForbiddenFile) {
        assert_eq!(
            found(&[(path, "")]),
            vec![(path.to_owned(), Finding::ForbiddenFile(kind))],
            "{path}"
        );
    }

    #[test]
    fn a_tfvars_file_at_any_depth_trips_the_guard() {
        trips("terraform.tfvars", ForbiddenFile::Tfvars);
        trips("deploy/bench/aws/prod.tfvars", ForbiddenFile::Tfvars);
        trips(
            "deploy/bench/aws/secrets.auto.tfvars",
            ForbiddenFile::Tfvars,
        );
    }

    #[test]
    fn a_state_file_and_its_backups_trip_the_guard() {
        trips("deploy/bench/aws/terraform.tfstate", ForbiddenFile::Tfstate);
        trips(
            "deploy/bench/aws/terraform.tfstate.backup",
            ForbiddenFile::Tfstate,
        );
        trips("terraform.tfstate.1700.backup", ForbiddenFile::Tfstate);
    }

    #[test]
    fn a_provider_lock_file_trips_the_guard() {
        trips(
            "deploy/bench/aws/.terraform.lock.hcl",
            ForbiddenFile::ProviderLock,
        );
    }

    #[test]
    fn the_example_variables_file_does_not_trip_the_guard() {
        assert_eq!(
            found(&[(
                "deploy/bench/aws/terraform.tfvars.example",
                "region = \"us-east-1\"\n"
            )]),
            vec![]
        );
    }

    #[test]
    fn a_file_that_only_mentions_the_extension_in_its_name_does_not_trip_the_guard() {
        assert_eq!(
            found(&[
                ("docs/tfvars.md", ""),
                ("docs/the-tfstate-notes.txt", ""),
                ("docs/lock.hcl", ""),
            ]),
            vec![]
        );
    }

    #[test]
    fn the_content_of_a_forbidden_file_is_reported_by_its_path_alone() {
        let text = format!("account_id = \"{}\"\n", twelve('4'));

        assert_eq!(
            found(&[("a.tfvars", &text)]),
            vec![(
                "a.tfvars".to_owned(),
                Finding::ForbiddenFile(ForbiddenFile::Tfvars)
            )]
        );
    }
}

mod the_gitignore {
    use super::*;

    #[test]
    fn a_gitignore_with_every_required_entry_passes() {
        assert_eq!(found(&[]), vec![]);
    }

    #[test]
    fn each_required_entry_missing_alone_is_reported_by_name() {
        for missing in REQUIRED_IGNORES {
            let without: Vec<_> = REQUIRED_IGNORES.iter().filter(|e| **e != missing).collect();
            let text = without
                .iter()
                .map(|entry| **entry)
                .collect::<Vec<_>>()
                .join("\n");

            assert_eq!(
                found(&[(".gitignore", &text)]),
                vec![(
                    ".gitignore".to_owned(),
                    Finding::IgnoreEntryMissing(missing.to_owned())
                )],
                "{missing}"
            );
        }
    }

    #[test]
    fn an_entry_is_matched_as_a_whole_line_ignoring_surrounding_space() {
        let text = format!(
            "  {}  \r\n# *.tfvars\n",
            full_gitignore().replace('\n', "\r\n")
        );

        assert_eq!(found(&[(".gitignore", &text)]), vec![]);
        assert_eq!(
            found(&[(".gitignore", "x*.tfvars\n# *.tfvars\n")])
                .iter()
                .filter(
                    |(_, finding)| *finding == Finding::IgnoreEntryMissing("*.tfvars".to_owned())
                )
                .count(),
            1
        );
    }

    #[test]
    fn a_repository_without_a_gitignore_is_reported_for_every_entry() {
        let mut files = tree(&[]);
        files.remove(Path::new(".gitignore"));

        let missing: Vec<_> = check(&files)
            .violations
            .into_iter()
            .map(|violation| violation.finding)
            .collect();

        assert_eq!(
            missing,
            REQUIRED_IGNORES
                .iter()
                .map(|entry| Finding::IgnoreEntryMissing((*entry).to_owned()))
                .collect::<Vec<_>>()
        );
    }
}

mod reporting {
    use super::*;

    #[test]
    fn violations_come_in_path_then_line_order_with_the_files_counted() {
        let text = format!("account {}\n\naccount {}\n", twelve('4'), twelve('5'));
        let report = check(&tree(&[("b.md", &text), ("a.md", &text)]));

        assert_eq!(report.files, 3);
        assert_eq!(
            report
                .violations
                .iter()
                .map(|v| (v.file.display().to_string(), v.finding.clone()))
                .collect::<Vec<_>>(),
            vec![
                ("a.md".to_owned(), account_number(1)),
                ("a.md".to_owned(), account_number(3)),
                ("b.md".to_owned(), account_number(1)),
                ("b.md".to_owned(), account_number(3)),
            ]
        );
    }

    #[test]
    fn a_violation_is_printed_with_its_place_and_kind_and_never_with_the_value() {
        let number = twelve('4');
        let access_key = key("AKIA");
        let text = format!("account {number}\narn:aws:iam::{number}:root\n{access_key}\n");
        let report = check(&tree(&[
            ("a.md", &text),
            ("x.tfvars", ""),
            ("x.tfstate", ""),
            ("sub/.terraform.lock.hcl", ""),
        ]));

        let printed = report.to_string();

        assert_eq!(
            printed,
            "a.md:1: a 12-digit number beside an AWS account marker\n\
             a.md:2: an ARN with an account id\n\
             a.md:3: an access key id\n\
             sub/.terraform.lock.hcl: an OpenTofu provider lock file is kept on each machine and never tracked\n\
             x.tfstate: an OpenTofu state file is never tracked\n\
             x.tfvars: a variables file is never tracked, only its .example\n\
             6 violations in 6 files scanned"
        );
        assert!(!printed.contains(&number) && !printed.contains(&access_key));
    }

    #[test]
    fn a_missing_gitignore_entry_is_printed_with_its_name() {
        let report = check(&tree(&[(".gitignore", "")]));

        assert_eq!(
            report.to_string().lines().next(),
            Some(".gitignore: lacks the entry `*.tfvars`")
        );
    }

    #[test]
    fn one_violation_reads_in_the_singular() {
        let report = check(&tree(&[("x.tfvars", "")]));

        assert!(
            report
                .to_string()
                .ends_with("\n1 violation in 2 files scanned")
        );
    }

    #[test]
    fn a_clean_report_says_where_the_file_list_came_from() {
        let mut report = check(&tree(&[("a.md", "# a")]));
        assert!(report.is_ok());
        assert_eq!(
            report.to_string(),
            "2 files scanned: none identifies an AWS account"
        );

        report.source = Some(Source::Git);
        assert_eq!(
            report.to_string(),
            "2 files scanned, as listed by git: none identifies an AWS account"
        );

        report.source = Some(Source::Tree {
            why: "no repository".to_owned(),
        });
        assert_eq!(
            report.to_string(),
            "2 files scanned, as found in the tree because git cannot be asked (no repository), \
             which leaves out what the repository ignores: none identifies an AWS account"
        );
    }

    #[test]
    fn one_file_reads_in_the_singular() {
        let mut files = BTreeMap::new();
        files.insert(PathBuf::from(".gitignore"), full_gitignore());

        assert_eq!(
            check(&files).to_string(),
            "1 file scanned: none identifies an AWS account"
        );
    }
}

mod collecting {
    use super::*;

    fn unreachable_git(_: &Path) -> io::Result<Vec<u8>> {
        Err(io::Error::other("git ls-files failed: not a repository"))
    }

    fn root_with(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("xtask-account-guard-{}-{name}", std::process::id()));
        drop(fs::remove_dir_all(&root));
        fs::create_dir_all(&root).unwrap();
        for (path, text) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        root
    }

    fn paths(scanned: &Scanned) -> Vec<String> {
        scanned
            .files
            .keys()
            .map(|path| path.display().to_string())
            .collect()
    }

    #[test]
    fn what_git_lists_is_read_with_its_text_and_nothing_else() {
        let root = root_with(
            "listed",
            &[
                ("a/one.md", "one"),
                ("two.txt", "two"),
                ("untracked.txt", "never listed"),
            ],
        );

        let scanned = collect(
            &root,
            |given| {
                assert_eq!(given, root);
                Ok(b"a/one.md\0two.txt\0".to_vec())
            },
            false,
        )
        .unwrap();

        assert_eq!(scanned.source, Source::Git);
        assert_eq!(paths(&scanned), ["a/one.md", "two.txt"]);
        assert_eq!(scanned.files[Path::new("a/one.md")], "one");
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn a_listed_file_that_is_gone_a_directory_or_a_link_is_left_out() {
        let root = root_with("odd", &[("kept.txt", "kept"), ("dir/inner.txt", "inner")]);
        std::os::unix::fs::symlink(root.join("dir"), root.join("link")).unwrap();
        std::os::unix::fs::symlink(root.join("kept.txt"), root.join("alias.txt")).unwrap();

        let scanned = collect(
            &root,
            |_| Ok(b"kept.txt\0gone.txt\0dir\0link\0alias.txt\0".to_vec()),
            true,
        )
        .unwrap();

        assert_eq!(paths(&scanned), ["kept.txt"]);
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn a_listed_file_that_is_not_utf8_is_read_with_its_ascii_intact() {
        let root = root_with("binary", &[]);
        let mut bytes = vec![0xff, 0xfe];
        bytes.extend_from_slice(b"account 4");
        fs::write(root.join("blob.bin"), bytes).unwrap();

        let scanned = collect(&root, |_| Ok(b"blob.bin\0".to_vec()), true).unwrap();

        assert!(scanned.files[Path::new("blob.bin")].ends_with("account 4"));
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn where_git_cannot_be_asked_the_tree_is_walked_and_the_reason_is_kept() {
        let root = root_with("walked", &[("a/one.md", "one"), ("two.txt", "two")]);

        let scanned = collect(&root, unreachable_git, false).unwrap();

        assert_eq!(
            scanned.source,
            Source::Tree {
                why: "git ls-files failed: not a repository".to_owned()
            }
        );
        assert_eq!(paths(&scanned), ["a/one.md", "two.txt"]);
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn the_walk_leaves_out_what_builds_tools_and_the_repository_ignore() {
        let root = root_with(
            "pruned",
            &[
                ("kept.txt", "k"),
                ("deep/kept.txt", "k"),
                ("target/x.txt", "x"),
                ("sdks/ts/node_modules/x.txt", "x"),
                ("sdks/java/build/x.txt", "x"),
                ("sdks/java/.gradle/x.txt", "x"),
                ("sdks/python/.venv/x.txt", "x"),
                ("a/__pycache__/x.txt", "x"),
                (".brief/x.txt", "x"),
                (".git/x.txt", "x"),
                ("dist/x.txt", "x"),
                ("coverage/x.txt", "x"),
                ("capture/x.txt", "x"),
                ("deploy/bench/aws/.terraform/x.txt", "x"),
                ("bench-results/x.txt", "x"),
                ("lcov.info", "x"),
                ("deep/.DS_Store", "x"),
                ("deploy/bench/aws/secrets.auto.tfvars", "x"),
                ("deploy/bench/aws/terraform.tfstate", "x"),
                ("deploy/bench/aws/.terraform.lock.hcl", "x"),
                ("deploy/bench/aws/crash.log", "x"),
            ],
        );

        let scanned = collect(&root, unreachable_git, false).unwrap();

        assert_eq!(paths(&scanned), ["deep/kept.txt", "kept.txt"]);
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn a_directory_named_like_a_root_only_ignore_is_walked_below_the_root() {
        let root = root_with(
            "rooted",
            &[("docs/dist/a.txt", "a"), ("docs/bench-results/b.txt", "b")],
        );

        let scanned = collect(&root, unreachable_git, false).unwrap();

        assert_eq!(
            paths(&scanned),
            ["docs/bench-results/b.txt", "docs/dist/a.txt"]
        );
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn where_git_is_required_and_cannot_be_asked_the_task_fails_with_the_reason() {
        let root = root_with("required", &[("a.txt", "a")]);

        let error = collect(&root, unreachable_git, true).unwrap_err();

        assert_eq!(
            error.to_string(),
            "git is required here (CI) and cannot be asked: git ls-files failed: not a repository"
        );
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn a_root_that_cannot_be_read_fails_the_walk() {
        let root =
            std::env::temp_dir().join(format!("xtask-account-guard-{}-absent", std::process::id()));
        drop(fs::remove_dir_all(&root));

        let error = collect(&root, unreachable_git, false).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn what_the_walk_finds_is_checked_like_what_git_lists() {
        let root = root_with(
            "end-to-end",
            &[
                (".gitignore", &full_gitignore()),
                ("ok.md", "nothing here"),
                ("bad.md", &format!("account {}", twelve('4'))),
            ],
        );

        let scanned = collect(&root, unreachable_git, false).unwrap();
        let report = check(&scanned.files);

        assert_eq!(
            report
                .violations
                .iter()
                .map(|v| (v.file.display().to_string(), v.finding.clone()))
                .collect::<Vec<_>>(),
            vec![("bad.md".to_owned(), account_number(1))]
        );
        drop(fs::remove_dir_all(&root));
    }
}
