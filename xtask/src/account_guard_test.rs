use std::fs;

use super::*;

/// What the repository's `.gitignore` must carry, spelled out here so that dropping one from the check fails a test.
const REQUIRED_IGNORES: [&str; 15] = [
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
];

fn check_files(files: &BTreeMap<PathBuf, String>) -> Report {
    check(files, &BTreeMap::new())
}

/// What the files say, leaving out that the test's tree has no `.gitignore` of its own.
fn content_findings(files: &BTreeMap<PathBuf, String>) -> Vec<Finding> {
    check_files(files)
        .violations
        .into_iter()
        .map(|violation| violation.finding)
        .filter(|finding| !matches!(finding, Finding::IgnoreEntryMissing(_)))
        .collect()
}

fn full_gitignore() -> String {
    REQUIRED_IGNORES.join("\n")
}

/// Twelve digits, built at run time so that this file holds none for the guard to find in itself.
fn twelve(digit: char) -> String {
    digit.to_string().repeat(12)
}

/// Three groups of four digits as the console writes them, built at run time for the same reason as [`twelve`].
fn grouped(separator: char) -> String {
    ["4444"; 3].join(&separator.to_string())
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
    check_files(&tree(files))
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

    /// Twenty two-byte characters: forty bytes, though only twenty characters.
    fn forty_bytes() -> String {
        "é".repeat(20)
    }

    fn forty_one_bytes() -> String {
        forty_bytes() + " "
    }

    fn bytes_between(text: &str, first_end: usize, second_start: usize) -> usize {
        text.get(first_end..second_start).unwrap().len()
    }

    #[test]
    fn a_marker_exactly_forty_bytes_after_the_number_is_beside_it() {
        let number = twelve('4');
        let text = format!("{number}{}account\n", forty_bytes());
        assert_eq!(bytes_between(&text, 12, text.find("account").unwrap()), 40);

        assert_eq!(
            found(&[("a.md", &text)]),
            on_line("a.md", 1, account_number)
        );
    }

    #[test]
    fn a_marker_forty_one_bytes_after_the_number_is_not_beside_it() {
        let number = twelve('4');
        let text = format!("{number}{}account\n", forty_one_bytes());
        assert_eq!(bytes_between(&text, 12, text.find("account").unwrap()), 41);

        assert_eq!(found(&[("a.md", &text)]), vec![]);
    }

    #[test]
    fn a_number_exactly_forty_bytes_after_the_marker_is_beside_it() {
        let text = format!("account{}{}\n", forty_bytes(), twelve('4'));
        let number_at = text.find('4').unwrap();
        assert_eq!(bytes_between(&text, "account".len(), number_at), 40);

        assert_eq!(
            found(&[("a.md", &text)]),
            on_line("a.md", 1, account_number)
        );
    }

    #[test]
    fn a_number_forty_one_bytes_after_the_marker_is_not_beside_it() {
        let text = format!("account{}{}\n", forty_one_bytes(), twelve('4'));
        let number_at = text.find('4').unwrap();
        assert_eq!(bytes_between(&text, "account".len(), number_at), 41);

        assert_eq!(found(&[("a.md", &text)]), vec![]);
    }

    #[test]
    fn the_console_form_of_an_account_number_with_dashes_trips_the_guard() {
        let text = format!("Account ID: {}\n", grouped('-'));

        assert_eq!(
            found(&[("a.md", &text)]),
            on_line("a.md", 1, account_number)
        );
    }

    #[test]
    fn an_account_number_in_groups_of_four_separated_by_spaces_trips_the_guard() {
        let text = format!(
            "the account {0} is ours\n{0} is the account\n",
            grouped(' ')
        );

        assert_eq!(
            found(&[("a.md", &text)]),
            vec![
                ("a.md".to_owned(), account_number(1)),
                ("a.md".to_owned(), account_number(2)),
            ]
        );
    }

    #[test]
    fn a_dashed_number_before_a_marker_is_beside_it_by_the_same_reach() {
        let at_forty = format!("{}{}account\n", grouped('-'), " ".repeat(40));
        let at_forty_one = format!("{}{}account\n", grouped('-'), " ".repeat(41));

        assert_eq!(
            found(&[("a.md", &at_forty)]),
            on_line("a.md", 1, account_number)
        );
        assert_eq!(found(&[("a.md", &at_forty_one)]), vec![]);
    }

    #[test]
    fn groups_of_four_that_are_not_exactly_three_alike_are_not_an_account_number() {
        let text = [
            "account 4444-4444-4444-4444",
            "account 4444 4444 4444 4444 4444",
            "account 4444-4444 4444",
            "account 4444-4444",
            "account 2024-01-15 12:30",
            "account 444-4444-4444",
            "account x4444-4444-4444",
            "account 4444-4444-4444x",
            "account 00000000-4444-4444-4444-444444444444x",
        ]
        .join("\n");

        assert_eq!(found(&[("a.md", &text)]), vec![]);
    }

    #[test]
    fn a_dashed_placeholder_is_a_placeholder() {
        let text = "account 0000-0000-0000\naccount 1234-5678-9012\n";

        assert_eq!(found(&[("a.md", text)]), vec![]);
    }

    #[test]
    fn a_dashed_number_that_is_not_beside_a_marker_does_not_trip_the_guard() {
        let text = "build 4444-4444-4444\nhits 4444 4444 4444\n";

        assert_eq!(found(&[("a.md", text)]), vec![]);
    }

    #[test]
    fn the_sign_in_and_console_hosts_of_an_account_are_markers() {
        let id = twelve('4');
        let text = format!(
            "https://{id}.signin.aws.amazon.com/console\nhttps://signin.aws.amazon.com/{id}\n"
        );

        assert_eq!(
            found(&[("a.md", &text)]),
            vec![
                ("a.md".to_owned(), account_number(1)),
                ("a.md".to_owned(), account_number(2)),
            ]
        );
    }

    #[test]
    fn a_console_address_without_a_number_beside_it_does_not_trip_the_guard() {
        let id = twelve('4');
        let far = "x".repeat(41);
        let text = format!(
            "https://signin.aws.amazon.com/console\nhttps://console.aws.amazon.com/ec2/home {far} {id}\n"
        );

        assert_eq!(found(&[("a.md", &text)]), vec![]);
    }

    #[test]
    fn a_bare_account_number_beside_the_attribute_that_takes_one_trips_the_guard() {
        let id = twelve('4');
        for line in [
            format!("\"AWS\": \"{id}\""),
            format!("identifiers = [\"{id}\"]"),
            format!("expected_bucket_owner = \"{id}\""),
            format!("owner_id = \"{id}\""),
            format!("registry_id = \"{id}\""),
            format!("\"OwnerId\": \"{id}\""),
            format!("\"RegistryId\": \"{id}\""),
            format!("\"ExpectedBucketOwner\": \"{id}\""),
            format!("principal = \"{id}\""),
        ] {
            assert_eq!(
                found(&[("a.tf", &line)]),
                on_line("a.tf", 1, account_number),
                "{line}"
            );
        }
    }

    #[test]
    fn the_attribute_markers_reach_forty_bytes_in_both_directions_and_no_further() {
        let id = twelve('4');
        for marker in ["principal", "owners", "owner-id", "expected_bucket_owner"] {
            let after_at_40 = format!("{marker}{}{id}", " ".repeat(40));
            let after_at_41 = format!("{marker}{}{id}", " ".repeat(41));
            let before_at_40 = format!("{id}{}{marker}", " ".repeat(40));
            let before_at_41 = format!("{id}{}{marker}", " ".repeat(41));

            assert_eq!(
                found(&[("a.tf", &after_at_40)]),
                on_line("a.tf", 1, account_number),
                "{marker} then 40"
            );
            assert_eq!(found(&[("a.tf", &after_at_41)]), vec![], "{marker} then 41");
            assert_eq!(
                found(&[("a.tf", &before_at_40)]),
                on_line("a.tf", 1, account_number),
                "40 then {marker}"
            );
            assert_eq!(
                found(&[("a.tf", &before_at_41)]),
                vec![],
                "41 then {marker}"
            );
        }
    }

    #[test]
    fn a_principal_whose_account_is_a_variable_or_a_placeholder_does_not_trip_the_guard() {
        let text = [
            "\"AWS\": \"${var.maintainer_role_arn}\"".to_owned(),
            "principal = \"123456789012\"".to_owned(),
            "principal = \"111122223333\"".to_owned(),
            "\"Principal\": {\"AWS\": \"444455556666\"}".to_owned(),
            "identifiers = [\"000000000000\"]".to_owned(),
        ]
        .join("\n");

        assert_eq!(found(&[("a.tf", &text)]), vec![]);
    }

    #[test]
    fn a_group_of_a_hyphenated_uuid_beside_a_marker_is_not_an_account_number() {
        let text = [
            "principal d_018f6b2a-0000-7000-8000-000000000001",
            "ControlPrincipal(d_018f6b2a-0000-7000-8000-444444444444)",
            "account 018f6b2a-0000-7000-8000-444444444444",
            "\"principal\": \"c_018F6B2A-0000-7000-8000-123456789012\"",
        ]
        .join("\n");

        assert_eq!(found(&[("a.rs", &text)]), vec![]);
    }

    #[test]
    fn a_twelve_digit_run_after_a_hyphen_that_is_not_a_uuid_group_still_trips() {
        let id = twelve('4');
        let text =
            format!("account x-{id}\naccount 7000-{id}\naccount 8000_{id}\naccount x-zzzz-{id}\n");

        assert_eq!(
            found(&[("a.md", &text)]),
            vec![
                ("a.md".to_owned(), account_number(1)),
                ("a.md".to_owned(), account_number(2)),
                ("a.md".to_owned(), account_number(3)),
                ("a.md".to_owned(), account_number(4)),
            ]
        );
    }

    #[test]
    fn a_marker_on_a_line_just_before_the_number_beside_a_value_marks_it() {
        let id = twelve('4');
        let shapes = [
            format!("variable = \"aws:SourceAccount\"\nvalues   = [\"{id}\"]"),
            format!("Principal = {{\n  AWS = \"{id}\"\n}}"),
            format!("principal:\n  AWS: {id}"),
            format!("data \"aws_ami\" \"x\" {{\n  owners = [\"{id}\"]\n}}"),
            format!("data \"aws_ami\" \"x\" {{\n  owners = [\n    \"{id}\",\n  ]\n}}"),
            format!("filter {{\n  name   = \"owner-id\"\n  values = [\"{id}\"]\n}}"),
            format!(
                "policy = jsonencode({{\n  Principal = {{\n    AWS = [\n      \"{id}\",\n    ]\n  }}\n}})"
            ),
        ];
        for text in shapes {
            let at = text.lines().position(|line| line.contains(&id)).unwrap() + 1;
            assert_eq!(
                found(&[("a.tf", &text)]),
                on_line("a.tf", at, account_number),
                "{text}"
            );
        }
    }

    #[test]
    fn a_marker_four_lines_before_the_number_marks_it_and_five_lines_before_does_not() {
        let id = twelve('4');
        let at_four = format!("account\n\n\n\n\"{id}\"\n");
        let at_five = format!("account\n\n\n\n\n\"{id}\"\n");

        assert_eq!(
            found(&[("a.md", &at_four)]),
            on_line("a.md", 5, account_number)
        );
        assert_eq!(found(&[("a.md", &at_five)]), vec![]);
    }

    #[test]
    fn a_marker_on_an_earlier_line_does_not_mark_a_number_that_is_not_written_as_a_value() {
        let id = twelve('4');
        let text = format!(
            "// the account\nlet started = {id};\nlet delta = {id} + 1;\nfoo({id})\nx == {id}\n"
        );

        assert_eq!(found(&[("a.rs", &text)]), vec![]);
    }

    #[test]
    fn a_marker_on_a_later_line_does_not_mark_a_number_before_it() {
        let id = twelve('4');
        let text = format!("values = [\"{id}\"]\naccount\n");

        assert_eq!(found(&[("a.tf", &text)]), vec![]);
    }

    #[test]
    fn an_owners_attribute_and_an_owner_id_filter_name_an_account_on_one_line() {
        let id = twelve('4');
        let text = format!("owners = [\"{id}\"]\nname = \"owner-id\" values = [\"{id}\"]\n");

        assert_eq!(
            found(&[("a.tf", &text)]),
            vec![
                ("a.tf".to_owned(), account_number(1)),
                ("a.tf".to_owned(), account_number(2)),
            ]
        );
    }

    #[test]
    fn a_dashed_number_after_a_marker_is_beside_it_by_the_same_reach() {
        let at_forty = format!("account{}{}\n", " ".repeat(40), grouped('-'));
        let at_forty_one = format!("account{}{}\n", " ".repeat(41), grouped('-'));

        assert_eq!(
            found(&[("a.md", &at_forty)]),
            on_line("a.md", 1, account_number)
        );
        assert_eq!(found(&[("a.md", &at_forty_one)]), vec![]);
    }

    #[test]
    fn an_escaped_boundary_before_an_arn_does_not_hide_it() {
        let id = twelve('4');
        let text = [
            format!("%22arn%3Aaws%3Aiam%3A%3A{id}%3Arole%2Fx"),
            format!("a%20arn%3Aaws%3Aiam%3A%3A{id}%3Aroot"),
            format!("q%27arn%3aaws%3aiam%3a%3a{id}%3aroot"),
            format!("k%3Darn%3Aaws%3Aiam%3A%3A{id}%3Aroot"),
            format!("l%5Barn%3Aaws%3Aiam%3A%3A{id}%3Aroot"),
            format!("{{\"a\":\"x\\narn:aws:iam::{id}:root\"}}"),
            format!("\\u0022arn\\u003aaws\\u003aiam\\u003a\\u003a{id}\\u003aroot"),
            format!("%2522arn%253Aaws%253Aiam%253A%253A{id}%253Aroot"),
        ]
        .join("\n");

        assert_eq!(
            found(&[("a.md", &text)]),
            (1..=8)
                .map(|line| ("a.md".to_owned(), arn(line)))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_bare_id_inside_encoded_quotes_is_a_twelve_digit_number() {
        let id = twelve('4');
        let text = format!("principal=%22{id}%22\naccount%3D%27{id}%27\n");

        assert_eq!(
            found(&[("a.md", &text)]),
            vec![
                ("a.md".to_owned(), account_number(1)),
                ("a.md".to_owned(), account_number(2)),
            ]
        );
    }

    #[test]
    fn an_escape_that_hides_no_arn_does_not_make_one() {
        let id = twelve('4');
        let text = [
            format!("%22warn%3A {id}"),
            format!("100%25 {id} %zz %3 %"),
            format!("\\u00zz \\u12 \\n{id}"),
            format!("\\u00e9arn:aws:iam::{id}:root"),
            "%41%42 and \\u0041".to_owned(),
        ]
        .join("\n");

        assert_eq!(found(&[("a.log", &text)]), vec![]);
    }

    #[test]
    fn a_marker_inside_a_longer_word_is_not_an_arn_prefix() {
        let id = twelve('4');
        let text = ["warn:", "WARN:", "yarn:", "learn:", "Learn:", "x9arn:"]
            .map(|word| format!("{word} {id}"))
            .join("\n");

        assert_eq!(found(&[("a.log", &text)]), vec![]);
    }

    #[test]
    fn an_arn_prefix_after_punctuation_or_an_underscore_or_in_capitals_is_a_marker() {
        let id = twelve('4');
        let text = format!("role_arn: {id}\n(arn:{id}\nARN: {id}\n\"arn\":\"arn:{id}\"\n");

        assert_eq!(
            found(&[("a.yaml", &text)]),
            vec![
                ("a.yaml".to_owned(), account_number(1)),
                ("a.yaml".to_owned(), account_number(2)),
                ("a.yaml".to_owned(), account_number(3)),
                ("a.yaml".to_owned(), account_number(4)),
            ]
        );
    }

    #[test]
    fn a_number_beside_a_marker_after_url_decoding_trips_the_guard() {
        let id = twelve('4');
        let text = format!("account%3A{id}\namazonaws.com%2F{id}\n");

        assert_eq!(
            found(&[("a.md", &text)]),
            vec![
                ("a.md".to_owned(), account_number(1)),
                ("a.md".to_owned(), account_number(2)),
            ]
        );
    }

    #[test]
    fn an_encoded_colon_or_slash_that_forms_no_marker_does_not_trip_the_guard() {
        let id = twelve('4');
        let text = format!("time%3A{id}\nstarted%2F{id}%2Fx\n%3A{id}%3A\n");

        assert_eq!(found(&[("a.md", &text)]), vec![]);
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
    fn an_arn_of_any_partition_text_with_an_account_field_is_an_arn() {
        let text = format!("arn:other:iam::{}:root\n", twelve('4'));

        assert_eq!(found(&[("a.md", &text)]), on_line("a.md", 1, arn));
    }

    #[test]
    fn an_arn_whose_partition_is_an_interpolation_trips_the_guard_once() {
        let id = twelve('4');
        let text = [
            format!("\"arn:${{data.aws_partition.current.partition}}:iam::{id}:role/x\""),
            format!("arn:${{ data.aws_partition.current.partition }}:iam::{id}:role/x"),
            format!("arn:${{var.china ? \"aws-cn\" : \"aws\"}}:kms:us-east-1:{id}:key/k"),
            format!("arn:${{var.partition}}:iam::{id}:root"),
        ]
        .join("\n");

        assert_eq!(
            found(&[("a.tf", &text)]),
            vec![
                ("a.tf".to_owned(), arn(1)),
                ("a.tf".to_owned(), arn(2)),
                ("a.tf".to_owned(), arn(3)),
                ("a.tf".to_owned(), arn(4)),
            ]
        );
    }

    #[test]
    fn an_interpolated_partition_with_an_account_that_is_not_a_number_does_not_trip_the_guard() {
        let text = [
            "arn:${data.aws_partition.current.partition}:iam::${data.aws_caller_identity.current.account_id}:role/x",
            "arn:${data.aws_partition.current.partition}:iam::${var.account_id}:role/x",
            "arn:${data.aws_partition.current.partition}:s3:::bench-bucket",
            "arn:${data.aws_partition.current.partition}:iam::aws:policy/ReadOnlyAccess",
            "arn:${var.partition}:kms:us-east-1:123456789012:key/k",
        ]
        .join("\n");

        assert_eq!(found(&[("a.tf", &text)]), vec![]);
    }

    #[test]
    fn an_arn_whose_account_field_ends_at_a_terminator_trips_the_guard_once() {
        let id = twelve('4');
        for terminator in [
            " ", "\t", "\"", "'", "`", ",", ")", "<", ">", ";", "\\", "[", "]", "{", "}", ":", "",
        ] {
            let text = format!("x arn:aws:iam::{id}{terminator}");

            assert_eq!(
                found(&[("a.md", &text)]),
                on_line("a.md", 1, arn),
                "{terminator:?}"
            );
        }
    }

    #[test]
    fn an_account_field_that_is_longer_or_has_a_letter_is_neither_an_arn_nor_a_number() {
        let id = twelve('4');
        let text = format!("arn:aws:iam::{id}5:role\narn:aws:iam::{id}x:role\n");

        assert_eq!(found(&[("a.md", &text)]), vec![]);
    }

    #[test]
    fn an_arn_encoded_for_a_url_trips_the_guard_once() {
        let id = twelve('4');
        let text =
            format!("arn%3Aaws%3Aiam%3A%3A{id}%3Arole%2Fbench\narn%3aaws%3aiam%3a%3a{id}%3arole\n");

        assert_eq!(
            found(&[("a.md", &text)]),
            vec![("a.md".to_owned(), arn(1)), ("a.md".to_owned(), arn(2))]
        );
    }

    #[test]
    fn an_encoded_arn_of_a_placeholder_or_a_template_does_not_trip_the_guard() {
        let text =
            "arn%3Aaws%3Aiam%3A%3A123456789012%3Arole\narn%3Aaws%3Aiam%3A%3Aaws%3Apolicy%2Fx\n";

        assert_eq!(found(&[("a.md", text)]), vec![]);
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
        let shorter: String = key("AKIA").chars().take(19).collect();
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

    #[test]
    fn a_key_with_one_lowercase_character_in_its_body_is_not_an_access_key_id() {
        let body = "Q7Q7Q7q7Q7Q7Q7Q7";
        let text = format!("AKIA{body}\nASIA{body}\n");

        assert_eq!(found(&[("a.txt", &text)]), vec![]);
    }

    #[test]
    fn a_key_with_a_character_outside_letters_and_digits_in_its_body_is_not_an_access_key_id() {
        let text = "AKIAQ7Q7Q7Q7-7Q7Q7Q7\nASIAQ7Q7Q7Q7_7Q7Q7Q7\n";

        assert_eq!(found(&[("a.txt", text)]), vec![]);
    }

    #[test]
    fn a_lowercase_prefix_with_an_uppercase_body_is_not_an_access_key_id() {
        let text = format!("akia{}\nasia{}\n", "Q7".repeat(8), "Q7".repeat(8));

        assert_eq!(found(&[("a.txt", &text)]), vec![]);
    }

    #[test]
    fn a_body_of_digits_alone_is_an_access_key_id() {
        let text = format!("AKIA{}\n", "7".repeat(16));

        assert_eq!(
            found(&[("a.txt", &text)]),
            on_line("a.txt", 1, access_key_id)
        );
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

    #[test]
    fn a_json_variables_file_at_any_depth_trips_the_guard() {
        trips("terraform.tfvars.json", ForbiddenFile::Tfvars);
        trips(
            "deploy/bench/aws/prod.auto.tfvars.json",
            ForbiddenFile::Tfvars,
        );
    }

    #[test]
    fn a_saved_plan_by_its_name_trips_the_guard() {
        trips("tfplan", ForbiddenFile::Plan);
        trips("deploy/bench/aws/bench.tfplan", ForbiddenFile::Plan);
    }

    #[test]
    fn a_saved_plan_of_any_name_trips_the_guard_by_what_it_holds() {
        let plan = "PK\u{3}\u{4}\u{14}\0tfplan\0 {} tfstate tfconfig/";

        assert_eq!(
            found(&[("deploy/bench/aws/out.bin", plan)]),
            vec![(
                "deploy/bench/aws/out.bin".to_owned(),
                Finding::ForbiddenFile(ForbiddenFile::Plan)
            )]
        );
    }

    #[test]
    fn an_archive_without_a_plan_and_text_that_mentions_one_do_not_trip_the_guard() {
        assert_eq!(
            found(&[
                ("fixture.jar", "PK\u{3}\u{4}\u{14}\0META-INF/MANIFEST.MF"),
                (
                    "docs/plan.md",
                    "run tofu plan -out=tfplan, then tofu show tfplan"
                ),
                ("docs/tfplan.md", ""),
                ("docs/the-tfplan-notes.txt", ""),
                ("deploy/bench/aws/terraform.tfvars.json.example", "{}"),
            ]),
            vec![]
        );
    }

    #[test]
    fn the_content_of_a_saved_plan_is_reported_by_its_path_alone() {
        let text = format!("PK\u{3}\u{4}tfplan account {}", twelve('4'));

        assert_eq!(
            found(&[("out.bin", &text)]),
            vec![(
                "out.bin".to_owned(),
                Finding::ForbiddenFile(ForbiddenFile::Plan)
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

        let missing: Vec<_> = check_files(&files)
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
        let report = check_files(&tree(&[("b.md", &text), ("a.md", &text)]));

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
        let report = check_files(&tree(&[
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
             6 violations in 5 files scanned"
        );
        assert!(!printed.contains(&number) && !printed.contains(&access_key));
    }

    #[test]
    fn a_missing_gitignore_entry_is_printed_with_its_name() {
        let report = check_files(&tree(&[(".gitignore", "")]));

        assert_eq!(
            report.to_string().lines().next(),
            Some(".gitignore: lacks the entry `*.tfvars`")
        );
    }

    #[test]
    fn one_violation_reads_in_the_singular() {
        let report = check_files(&tree(&[("x.tfvars", "")]));

        assert!(
            report
                .to_string()
                .ends_with("\n1 violation in 2 files scanned")
        );
    }

    #[test]
    fn a_clean_report_says_where_the_file_list_came_from() {
        let mut report = check_files(&tree(&[("a.md", "# a")]));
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
            check_files(&files).to_string(),
            "1 file scanned: none identifies an AWS account"
        );
    }

    #[test]
    fn each_forbidden_kind_is_printed_with_what_it_is_and_why() {
        let report = check_files(&tree(&[
            ("a.tfvars.json", ""),
            ("b.tfplan", ""),
            ("c.tfvars", ""),
        ]));

        assert_eq!(
            report.to_string(),
            "a.tfvars.json: a variables file is never tracked, only its .example\n\
             b.tfplan: an OpenTofu saved plan holds the whole state and is never tracked\n\
             c.tfvars: a variables file is never tracked, only its .example\n\
             3 violations in 4 files scanned"
        );
    }
}

mod collecting {
    use super::*;

    fn unreachable_git(_: &Path) -> io::Result<Vec<u8>> {
        Err(io::Error::other("git ls-files failed: not a repository"))
    }

    fn no_index() -> impl FnOnce(&Path) -> io::Result<BTreeMap<PathBuf, Vec<u8>>> {
        |_| Ok(BTreeMap::new())
    }

    /// A directory that is removed when the test ends, however it ends.
    struct Root(PathBuf);

    impl std::ops::Deref for Root {
        type Target = Path;

        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl AsRef<Path> for Root {
        fn as_ref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            drop(fs::remove_dir_all(&self.0));
        }
    }

    fn root_with(name: &str, files: &[(&str, &str)]) -> Root {
        let root =
            std::env::temp_dir().join(format!("xtask-account-guard-{}-{name}", std::process::id()));
        drop(fs::remove_dir_all(&root));
        let root = Root(root);
        fs::create_dir_all(&*root).unwrap();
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
                assert_eq!(given, &*root);
                Ok(b"a/one.md\0two.txt\0".to_vec())
            },
            no_index(),
            false,
        )
        .unwrap();

        assert_eq!(scanned.source, Source::Git);
        assert_eq!(paths(&scanned), ["a/one.md", "two.txt"]);
        assert_eq!(scanned.files[Path::new("a/one.md")], "one");
    }

    #[test]
    fn a_listed_file_that_is_gone_a_directory_or_a_link_is_left_out() {
        let root = root_with("odd", &[("kept.txt", "kept"), ("dir/inner.txt", "inner")]);
        std::os::unix::fs::symlink(root.join("dir"), root.join("link")).unwrap();
        std::os::unix::fs::symlink(root.join("kept.txt"), root.join("alias.txt")).unwrap();

        let scanned = collect(
            &root,
            |_| Ok(b"kept.txt\0gone.txt\0dir\0link\0alias.txt\0".to_vec()),
            no_index(),
            true,
        )
        .unwrap();

        assert_eq!(paths(&scanned), ["kept.txt"]);
    }

    #[test]
    fn a_listed_file_that_is_not_utf8_is_read_with_its_ascii_intact() {
        let root = root_with("binary", &[]);
        let mut bytes = vec![0xff, 0xfe];
        bytes.extend_from_slice(b"account 4");
        fs::write(root.join("blob.bin"), bytes).unwrap();

        let scanned = collect(&root, |_| Ok(b"blob.bin\0".to_vec()), no_index(), true).unwrap();

        assert!(scanned.files[Path::new("blob.bin")].ends_with("account 4"));
    }

    #[test]
    fn where_git_cannot_be_asked_the_tree_is_walked_and_the_reason_is_kept() {
        let root = root_with("walked", &[("a/one.md", "one"), ("two.txt", "two")]);

        let scanned = collect(&root, unreachable_git, no_index(), false).unwrap();

        assert_eq!(
            scanned.source,
            Source::Tree {
                why: "git ls-files failed: not a repository".to_owned()
            }
        );
        assert_eq!(paths(&scanned), ["a/one.md", "two.txt"]);
    }

    /// The repository's own `.gitignore` files, at the paths they have in it.
    const REAL_GITIGNORES: [(&str, &str); 7] = [
        (".gitignore", include_str!("../../.gitignore")),
        (
            "sdks/python/.gitignore",
            include_str!("../../sdks/python/.gitignore"),
        ),
        (
            "sdks/python/fixtures/.gitignore",
            include_str!("../../sdks/python/fixtures/.gitignore"),
        ),
        (
            "sdks/java/.gitignore",
            include_str!("../../sdks/java/.gitignore"),
        ),
        (
            "sdks/java/fixtures/.gitignore",
            include_str!("../../sdks/java/fixtures/.gitignore"),
        ),
        (
            "sdks/ts/.gitignore",
            include_str!("../../sdks/ts/.gitignore"),
        ),
        (
            "sdks/ts/fixtures/.gitignore",
            include_str!("../../sdks/ts/fixtures/.gitignore"),
        ),
    ];

    fn root_with_real_gitignores(name: &str, files: &[(&str, &str)]) -> Root {
        let mut all: Vec<(&str, &str)> = REAL_GITIGNORES.to_vec();
        all.extend_from_slice(files);
        root_with(name, &all)
    }

    fn without_gitignores(scanned: &Scanned) -> Vec<String> {
        paths(scanned)
            .into_iter()
            .filter(|path| !path.ends_with(".gitignore"))
            .collect()
    }

    #[test]
    fn the_walk_leaves_out_what_the_repositorys_own_gitignores_name() {
        let ignored = [
            "target/x.txt",
            "sdks/ts/node_modules/x.txt",
            "sdks/ts/dist/x.txt",
            "sdks/ts/coverage/x.txt",
            "sdks/ts/checks/.gen/x.txt",
            "sdks/ts/tsconfig.tsbuildinfo",
            "sdks/ts/fixtures/caller",
            "sdks/ts/fixtures/generated/x.txt",
            "sdks/java/build/x.txt",
            "sdks/java/.gradle/x.txt",
            "sdks/java/.kotlin/x.txt",
            "sdks/java/src/A.class",
            "sdks/java/fixtures/responder",
            "sdks/python/.venv/x.txt",
            "sdks/python/.mypy_cache/x.txt",
            "sdks/python/pkg.egg-info/x.txt",
            "sdks/python/htmlcov/x.txt",
            "sdks/python/src/build/x.txt",
            "sdks/python/fixtures/generated/x.txt",
            "a/__pycache__/x.txt",
            ".brief/x.txt",
            ".git/x.txt",
            ".idea/x.txt",
            ".vscode/x.txt",
            "dist/x.txt",
            "coverage/x.txt",
            "capture/x.txt",
            "mutants.out/log.txt",
            "deploy/bench/aws/.terraform/x.txt",
            "bench-results/x.txt",
            "lcov.info",
            "deep/.DS_Store",
            "deep/x.swp",
            "deep/x~",
            "deploy/bench/aws/secrets.auto.tfvars",
            "deploy/bench/aws/terraform.tfvars.json",
            "deploy/bench/aws/terraform.tfstate",
            "deploy/bench/aws/.terraform.lock.hcl",
            "deploy/bench/aws/crash.log",
            "deploy/bench/aws/backend.hcl",
        ];
        let kept = [
            "kept.txt",
            "deep/kept.txt",
            "deploy/bench/aws/build/x.tf",
            "deploy/bench/aws/node_modules/x.tf",
            "deploy/bench/aws/.gradle/x.tf",
            "deploy/bench/aws/.venv/x.tf",
            "sdks/ts/build/x.txt",
            "sdks/java/dist/x.txt",
            "sdks/python/node_modules/x.txt",
            "sdks/ts/fixtures/other.txt",
            "docs/dist/a.txt",
            "docs/coverage/a.txt",
            "docs/bench-results/b.txt",
            "docs/target/c.txt",
            "sdks/ts/src/target/d.txt",
            "sdks/java/fixtures/deeper/caller",
        ];
        let files: Vec<(&str, &str)> = ignored
            .iter()
            .chain(&kept)
            .map(|path| (*path, "x"))
            .collect();
        let root = root_with_real_gitignores("pruned", &files);

        let scanned = collect(&root, unreachable_git, no_index(), false).unwrap();

        let mut expected: Vec<String> = kept.iter().map(|path| (*path).to_owned()).collect();
        expected.sort();
        assert_eq!(without_gitignores(&scanned), expected);
    }

    #[test]
    fn a_directory_named_like_a_root_only_ignore_is_walked_below_the_root() {
        let root = root_with(
            "rooted",
            &[("docs/dist/a.txt", "a"), ("docs/bench-results/b.txt", "b")],
        );

        let scanned = collect(&root, unreachable_git, no_index(), false).unwrap();

        assert_eq!(
            paths(&scanned),
            ["docs/bench-results/b.txt", "docs/dist/a.txt"]
        );
    }

    #[test]
    fn every_sample_is_a_path_the_real_gitignore_names_by_its_entry() {
        let gitignore: Vec<&str> = REAL_GITIGNORES[0].1.lines().map(str::trim).collect();

        for (entry, _) in IGNORED_SAMPLES {
            assert!(
                gitignore.contains(&entry),
                "{entry} is not a line of .gitignore"
            );
        }
        for entry in REQUIRED_IGNORES {
            assert!(
                gitignore.contains(&entry),
                "{entry} is not a line of .gitignore"
            );
        }
    }

    #[test]
    fn a_gitignore_of_the_tree_walked_is_what_decides_what_is_left_out() {
        let root = root_with(
            "own-rules",
            &[
                (
                    ".gitignore",
                    "# a comment\n\n/rooted\nanywhere\n*.out\nonly-dirs/\n",
                ),
                ("sub/.gitignore", "local.txt\n/here\n!local.txt\n"),
                ("rooted", "r"),
                ("sub/rooted", "r"),
                ("anywhere/x", "a"),
                ("deep/anywhere/x", "a"),
                ("shallow/anywhere", "a file of that name"),
                ("a.out", "o"),
                ("deep/b.out", "o"),
                ("only-dirs", "a file"),
                ("deep/only-dirs/x", "d"),
                ("sub/local.txt", "l"),
                ("sub/here", "h"),
                ("sub/inner/here", "h"),
                ("other/local.txt", "l"),
                ("sub3/.gitignore", "x.txt\n"),
                ("sub3/x.txt", "x"),
                ("other/x.txt", "x"),
                ("sub2/.gitignore", "/here\n"),
                ("sub2/here", "h"),
                ("sub2/inner/here", "h"),
                ("here", "h"),
            ],
        );

        let scanned = collect(&root, unreachable_git, no_index(), false).unwrap();

        assert_eq!(
            without_gitignores(&scanned),
            [
                "here",
                "only-dirs",
                "other/local.txt",
                "other/x.txt",
                "sub/here",
                "sub/inner/here",
                "sub/local.txt",
                "sub/rooted",
                "sub2/inner/here",
            ]
        );
    }

    #[test]
    fn a_pattern_the_walk_cannot_read_leaves_out_nothing() {
        let root = root_with(
            "unread",
            &[
                (".gitignore", "a*b\n*.tf.*\n?x\n[ab]c\n**/deep\n"),
                ("axb", "x"),
                ("m.tf.bak", "x"),
                ("zx", "x"),
                ("ac", "x"),
                ("deep", "x"),
            ],
        );

        let scanned = collect(&root, unreachable_git, no_index(), false).unwrap();

        assert_eq!(
            without_gitignores(&scanned),
            ["ac", "axb", "deep", "m.tf.bak", "zx"]
        );
    }

    const MAX_READ: usize = 4 * 1024 * 1024;

    #[test]
    fn a_file_larger_than_the_cap_is_read_up_to_the_cap_and_no_further() {
        let id = twelve('4');
        let big = format!("{}account {id}\n", "x".repeat(MAX_READ));
        let root = root_with("big", &[("big.log", &big)]);

        let scanned = collect(&root, unreachable_git, no_index(), false).unwrap();

        assert_eq!(scanned.files[Path::new("big.log")].len(), MAX_READ);
        assert_eq!(content_findings(&scanned.files), vec![]);
    }

    #[test]
    fn a_file_of_exactly_the_cap_is_read_whole() {
        let text = "x".repeat(MAX_READ);
        let root = root_with("exact", &[("exact.log", &text)]);

        let scanned = collect(&root, unreachable_git, no_index(), false).unwrap();

        assert_eq!(scanned.files[Path::new("exact.log")].len(), MAX_READ);
    }

    #[test]
    fn a_binary_file_is_not_read_but_a_zip_is() {
        let id = twelve('4');
        let root = root_with("binary-kinds", &[]);
        let mut binary = b"\x7fELF\0\0account ".to_vec();
        binary.extend_from_slice(id.as_bytes());
        fs::write(root.join("a.bin"), &binary).unwrap();
        fs::write(root.join("plan.zip"), b"PK\x03\x04\0\0tfplan\0").unwrap();
        fs::write(root.join("text.txt"), "text").unwrap();

        let scanned = collect(&root, unreachable_git, no_index(), false).unwrap();

        assert_eq!(paths(&scanned), ["plan.zip", "text.txt"]);
        assert_eq!(
            content_findings(&scanned.files),
            [Finding::ForbiddenFile(ForbiddenFile::Plan)]
        );
    }

    fn index_of(
        edits: &[(&str, &[u8])],
    ) -> impl FnOnce(&Path) -> io::Result<BTreeMap<PathBuf, Vec<u8>>> {
        let edits: BTreeMap<PathBuf, Vec<u8>> = edits
            .iter()
            .map(|(path, bytes)| (PathBuf::from(path), bytes.to_vec()))
            .collect();
        move |_| Ok(edits)
    }

    #[test]
    fn what_the_index_holds_that_the_working_copy_no_longer_does_is_scanned_with_its_own_text() {
        let id = twelve('4');
        let staged = format!("\n\naccount {id}\n");
        let root = root_with("staged", &[("a.tf", "clean now\n")]);

        let scanned = collect(
            &root,
            |_| Ok(b"a.tf\0".to_vec()),
            index_of(&[("a.tf", staged.as_bytes())]),
            true,
        )
        .unwrap();
        let report = check(&scanned.files, &scanned.staged);

        assert_eq!(scanned.files[Path::new("a.tf")], "clean now\n");
        assert_eq!(scanned.staged[Path::new("a.tf")], staged);
        assert_eq!(
            report
                .violations
                .iter()
                .map(|v| (v.file.display().to_string(), v.finding.clone(), v.staged))
                .filter(|(_, finding, _)| matches!(finding, Finding::AccountNumber { .. }))
                .collect::<Vec<_>>(),
            [("a.tf".to_owned(), account_number(3), true)]
        );
        assert!(report.to_string().lines().any(
            |line| line == "a.tf (as staged):3: a 12-digit number beside an AWS account marker"
        ));
    }

    #[test]
    fn a_staged_copy_and_a_working_copy_that_both_hold_an_id_are_both_reported() {
        let id = twelve('4');
        let text = format!("account {id}\n");
        let root = root_with("both", &[("a.tf", &text)]);

        let scanned = collect(
            &root,
            |_| Ok(b"a.tf\0".to_vec()),
            index_of(&[("a.tf", text.as_bytes())]),
            true,
        )
        .unwrap();

        assert_eq!(
            check(&scanned.files, &scanned.staged)
                .violations
                .iter()
                .filter(|v| matches!(v.finding, Finding::AccountNumber { .. }))
                .map(|v| (v.file.display().to_string(), v.staged))
                .collect::<Vec<_>>(),
            [("a.tf".to_owned(), false), ("a.tf".to_owned(), true)]
        );
    }

    #[test]
    fn a_file_staged_and_then_deleted_is_reported_by_its_name_once_and_never_twice() {
        let root = root_with("deleted", &[("kept.tfvars", "")]);

        let scanned = collect(
            &root,
            |_| Ok(b"gone.tfvars\0kept.tfvars\0".to_vec()),
            index_of(&[("gone.tfvars", b"x"), ("kept.tfvars", b"y")]),
            true,
        )
        .unwrap();
        let forbidden: Vec<_> = check(&scanned.files, &scanned.staged)
            .violations
            .into_iter()
            .filter(|v| matches!(v.finding, Finding::ForbiddenFile(_)))
            .map(|v| (v.file.display().to_string(), v.staged))
            .collect();

        assert_eq!(
            forbidden,
            [
                ("gone.tfvars".to_owned(), true),
                ("kept.tfvars".to_owned(), false)
            ]
        );
    }

    #[test]
    fn a_staged_binary_is_not_read_and_a_staged_blob_over_the_cap_is_cut() {
        let id = twelve('4');
        let big = format!("{}account {id}", "x".repeat(MAX_READ));
        let root = root_with("staged-kinds", &[]);

        let scanned = collect(
            &root,
            |_| Ok(Vec::new()),
            index_of(&[("a.bin", b"\0\0account"), ("big.txt", big.as_bytes())]),
            true,
        )
        .unwrap();

        assert_eq!(scanned.staged.len(), 1);
        assert_eq!(scanned.staged[Path::new("big.txt")].len(), MAX_READ);
    }

    #[test]
    fn the_index_is_not_asked_where_git_cannot_be_asked_and_its_failure_fails_the_scan() {
        let root = root_with("index-asked", &[("a.txt", "a")]);

        let walked = collect(
            &root,
            unreachable_git,
            |_| Err(io::Error::other("the index must not be asked")),
            false,
        )
        .unwrap();
        let error = collect(
            &root,
            |_| Ok(b"a.txt\0".to_vec()),
            |_| Err(io::Error::other("git diff failed: boom")),
            true,
        )
        .unwrap_err();

        assert!(walked.staged.is_empty());
        assert_eq!(error.to_string(), "git diff failed: boom");
    }

    #[test]
    fn where_git_is_required_and_cannot_be_asked_the_task_fails_with_the_reason() {
        let root = root_with("required", &[("a.txt", "a")]);

        let error = collect(&root, unreachable_git, no_index(), true).unwrap_err();

        assert_eq!(
            error.to_string(),
            "git is required here (CI) and cannot be asked: git ls-files failed: not a repository"
        );
    }

    #[test]
    fn a_root_that_cannot_be_read_fails_the_walk() {
        let root =
            std::env::temp_dir().join(format!("xtask-account-guard-{}-absent", std::process::id()));
        drop(fs::remove_dir_all(&root));

        let error = collect(&root, unreachable_git, no_index(), false).unwrap_err();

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

        let scanned = collect(&root, unreachable_git, no_index(), false).unwrap();
        let report = check_files(&scanned.files);

        assert_eq!(
            report
                .violations
                .iter()
                .map(|v| (v.file.display().to_string(), v.finding.clone()))
                .collect::<Vec<_>>(),
            vec![("bad.md".to_owned(), account_number(1))]
        );
    }

    /// One path for each entry `.gitignore` must carry, each holding what the guard would report.
    const IGNORED_SAMPLES: [(&str, &str); 15] = [
        ("*.tfvars", "deploy/bench/aws/prod.tfvars"),
        ("*.auto.tfvars", "deploy/bench/aws/secrets.auto.tfvars"),
        ("backend.hcl", "deploy/bench/aws/backend.hcl"),
        (".terraform/", "deploy/bench/aws/.terraform/modules.json"),
        ("*.tfstate", "deploy/bench/aws/terraform.tfstate"),
        ("*.tfstate.*", "deploy/bench/aws/terraform.tfstate.backup"),
        (
            ".terraform.lock.hcl",
            "deploy/bench/aws/.terraform.lock.hcl",
        ),
        ("crash.log", "deploy/bench/aws/crash.log"),
        ("deploy/bench/aws/ssh_config", "deploy/bench/aws/ssh_config"),
        ("deploy/bench/aws/.envrc", "deploy/bench/aws/.envrc"),
        ("/bench-results/", "bench-results/run/raw.txt"),
        ("*.tfvars.json", "deploy/bench/aws/terraform.tfvars.json"),
        ("*.tfplan", "deploy/bench/aws/bench.tfplan"),
        ("tfplan", "deploy/bench/aws/tfplan"),
        ("mutants.out/", "mutants.out/outcomes.json"),
    ];

    #[test]
    fn the_samples_cover_every_entry_the_gitignore_must_carry() {
        let covered: Vec<&str> = IGNORED_SAMPLES.iter().map(|(entry, _)| *entry).collect();

        assert_eq!(covered, REQUIRED_IGNORES);
    }

    #[test]
    fn the_walk_leaves_out_every_path_the_gitignore_must_keep_out_whatever_it_holds() {
        let held = format!("role_arn = \"arn:aws:iam::{}:role/x\"\n", twelve('4'));
        for (entry, path) in IGNORED_SAMPLES {
            let root = root_with_real_gitignores(
                &format!("ignored-{}", path.replace('/', "-")),
                &[(path, &held)],
            );

            let scanned = collect(&root, unreachable_git, no_index(), false).unwrap();

            assert_eq!(
                without_gitignores(&scanned),
                Vec::<String>::new(),
                "{entry}: {path}"
            );
        }
    }

    #[test]
    fn the_walk_reads_what_only_looks_like_an_ignored_path() {
        let root = root_with(
            "lookalikes",
            &[
                ("deploy/bench/aws/backend.hcl.example", "x"),
                ("docs/ssh_config", "x"),
                ("docs/.envrc", "x"),
                ("deploy/bench/aws/terraform.tfvars.json.example", "x"),
                ("deploy/bench/aws/tfplan.md", "x"),
                ("deploy/other/.envrc", "x"),
            ],
        );

        let scanned = collect(&root, unreachable_git, no_index(), false).unwrap();

        assert_eq!(
            paths(&scanned),
            [
                "deploy/bench/aws/backend.hcl.example",
                "deploy/bench/aws/terraform.tfvars.json.example",
                "deploy/bench/aws/tfplan.md",
                "deploy/other/.envrc",
                "docs/.envrc",
                "docs/ssh_config",
            ]
        );
    }

    #[test]
    fn a_maintainers_own_ignored_files_do_not_trip_the_gate_where_the_tree_is_walked() {
        let held = format!(
            "role_arn = \"arn:aws:iam::{0}:role/x\"\nexport TF_VAR_role=arn:aws:iam::{0}:root\n",
            twelve('4')
        );
        let root = root_with(
            "own-files",
            &[
                (".gitignore", &full_gitignore()),
                ("deploy/bench/aws/backend.hcl", &held),
                ("deploy/bench/aws/.envrc", &held),
                ("deploy/bench/aws/ssh_config", &held),
                ("deploy/bench/aws/main.tf", "# nothing here"),
            ],
        );

        let scanned = collect(&root, unreachable_git, no_index(), false).unwrap();
        let report = check_files(&scanned.files);

        assert_eq!(report.violations, vec![]);
        assert_eq!(paths(&scanned), [".gitignore", "deploy/bench/aws/main.tf"]);
    }
}
