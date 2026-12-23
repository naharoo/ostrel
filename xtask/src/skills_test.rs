use std::fs;

use super::*;

const VERSION: &str = "1.2.3";

fn front(lines: &[&str], body: &str) -> String {
    format!("---\n{}\n---\n{body}", lines.join("\n"))
}

fn md(name: &str, description: &str, license: &str, version: &str, body: &str) -> String {
    front(
        &[
            &format!("name: {name}"),
            &format!("description: {description}"),
            &format!("license: {license}"),
            "metadata:",
            &format!("  version: \"{version}\""),
            "  author: naharoo",
        ],
        body,
    )
}

fn valid(name: &str) -> String {
    md(name, "Does a thing.", "Apache-2.0", VERSION, "# Body\n")
}

/// A tree that carries `files` and every directory above them.
fn tree(files: &[(&str, &str)]) -> Tree {
    let mut tree = Tree::default();
    for (path, text) in files {
        tree.dirs.extend(
            Path::new(path)
                .ancestors()
                .skip(1)
                .filter(|dir| !dir.as_os_str().is_empty())
                .map(Path::to_path_buf),
        );
        tree.files.insert(PathBuf::from(path), (*text).to_owned());
    }
    tree
}

fn found(tree: &Tree) -> Vec<(String, Option<usize>, Problem)> {
    check(VERSION, tree)
        .violations
        .into_iter()
        .map(|v| (v.file.display().to_string(), v.line, v.problem))
        .collect()
}

fn only_problem(files: &[(&str, &str)]) -> Vec<(String, Option<usize>, Problem)> {
    found(&tree(files))
}

fn ops(text: &str) -> Vec<(String, Option<usize>, Problem)> {
    only_problem(&[("skills/ops/SKILL.md", text)])
}

fn at(file: &str, line: Option<usize>, problem: Problem) -> (String, Option<usize>, Problem) {
    (file.to_owned(), line, problem)
}

const OPS: &str = "skills/ops/SKILL.md";

// ---- the skills directory and its entries

#[test]
fn a_valid_skill_with_a_reference_passes_and_is_counted() {
    let report = check(
        VERSION,
        &tree(&[
            (OPS, &valid("ops")),
            (
                "skills/ops/references/a.md",
                "# A\nsee [the skill](../SKILL.md)\n",
            ),
        ]),
    );

    assert_eq!(report.violations, vec![]);
    assert_eq!((report.skills, report.files), (1, 2));
}

#[test]
fn two_valid_skills_and_the_evals_file_pass() {
    let report = check(
        VERSION,
        &tree(&[
            (OPS, &valid("ops")),
            ("skills/dev/SKILL.md", &valid("dev")),
            ("skills/EVALS.md", "# Evals\n"),
        ]),
    );

    assert_eq!(report.violations, vec![]);
    assert_eq!(report.skills, 2);
}

#[test]
fn an_empty_skills_directory_is_refused() {
    let mut empty = Tree::default();
    empty.dirs.insert(PathBuf::from("skills"));

    assert_eq!(found(&empty), [at("skills", None, Problem::NoSkills)]);
}

#[test]
fn a_skills_directory_with_only_the_evals_file_is_refused() {
    assert_eq!(
        only_problem(&[("skills/EVALS.md", "# Evals\n")]),
        [at("skills", None, Problem::NoSkills)]
    );
}

#[test]
fn a_skill_directory_without_a_skill_file_is_reported() {
    assert_eq!(
        only_problem(&[("skills/ops/references/a.md", "# A\n")]),
        [at("skills/ops", None, Problem::NoSkillFile)]
    );
}

#[test]
fn an_empty_skill_directory_is_reported_as_without_a_skill_file() {
    let mut empty = tree(&[(OPS, &valid("ops"))]);
    empty.dirs.insert(PathBuf::from("skills/hollow"));

    assert_eq!(
        found(&empty),
        [at("skills/hollow", None, Problem::NoSkillFile)]
    );
}

#[test]
fn a_file_directly_under_skills_other_than_evals_is_refused() {
    assert_eq!(
        only_problem(&[(OPS, &valid("ops")), ("skills/README.md", "# Readme\n")]),
        [at("skills/README.md", None, Problem::StrayFile)]
    );
}

#[test]
fn a_symbolic_link_under_skills_is_refused_wherever_it_sits() {
    let mut linked = tree(&[(OPS, &valid("ops"))]);
    linked
        .symlinks
        .insert(PathBuf::from("skills/ops/references"));

    assert_eq!(
        found(&linked),
        [at("skills/ops/references", None, Problem::Symlink)]
    );
}

// ---- the frontmatter

#[test]
fn a_skill_file_that_does_not_start_with_a_fence_has_no_frontmatter() {
    assert_eq!(
        ops("# Title\n---\nname: ops\n---\n"),
        [at(OPS, Some(1), Problem::NoFrontmatter)]
    );
}

#[test]
fn an_empty_skill_file_has_no_frontmatter() {
    assert_eq!(ops(""), [at(OPS, Some(1), Problem::NoFrontmatter)]);
}

#[test]
fn a_fence_that_is_never_closed_is_reported() {
    assert_eq!(
        ops("---\nname: ops\n"),
        [at(OPS, Some(1), Problem::UnclosedFrontmatter)]
    );
}

#[test]
fn a_frontmatter_line_that_is_not_a_key_and_value_is_reported_with_its_line() {
    let text = front(
        &[
            "name: ops",
            "description: Does a thing.",
            "this is not a pair",
            "license: Apache-2.0",
            "metadata:",
            "  version: \"1.2.3\"",
        ],
        "",
    );

    assert_eq!(ops(&text), [at(OPS, Some(4), Problem::MalformedLine)]);
}

#[test]
fn an_indented_line_outside_the_metadata_block_is_reported() {
    let text = front(
        &[
            "name: ops",
            "  stray: 1",
            "description: Does a thing.",
            "license: Apache-2.0",
            "metadata:",
            "  version: \"1.2.3\"",
        ],
        "",
    );

    assert_eq!(ops(&text), [at(OPS, Some(3), Problem::MalformedLine)]);
}

#[test]
fn an_inline_value_on_metadata_is_reported() {
    let text = front(
        &[
            "name: ops",
            "description: Does a thing.",
            "license: Apache-2.0",
            "metadata: nope",
        ],
        "",
    );

    assert_eq!(
        ops(&text),
        [
            at(OPS, Some(5), Problem::MalformedLine),
            at(OPS, None, Problem::MissingKey("metadata.version")),
        ]
    );
}

#[test]
fn a_quoted_value_that_is_never_closed_is_reported() {
    let text = front(
        &[
            "name: ops",
            "description: \"never closed",
            "license: Apache-2.0",
            "metadata:",
            "  version: \"1.2.3\"",
        ],
        "",
    );

    assert_eq!(
        ops(&text),
        [
            at(OPS, Some(3), Problem::MalformedLine),
            at(OPS, None, Problem::MissingKey("description")),
        ]
    );
}

#[test]
fn a_block_scalar_description_is_refused_with_its_line() {
    let text = front(
        &[
            "name: ops",
            "description: >",
            "  folded text",
            "license: Apache-2.0",
            "metadata:",
            "  version: \"1.2.3\"",
        ],
        "",
    );

    assert_eq!(
        ops(&text),
        [
            at(OPS, Some(3), Problem::BlockScalar("description".to_owned())),
            at(OPS, Some(4), Problem::MalformedLine),
            at(OPS, None, Problem::MissingKey("description")),
        ]
    );
}

#[test]
fn a_key_set_twice_is_reported_at_its_second_line() {
    let text = front(
        &[
            "name: ops",
            "name: ops",
            "description: Does a thing.",
            "license: Apache-2.0",
            "metadata:",
            "  version: \"1.2.3\"",
        ],
        "",
    );

    assert_eq!(
        ops(&text),
        [at(OPS, Some(3), Problem::DuplicateKey("name".to_owned()))]
    );
}

#[test]
fn a_top_level_key_outside_the_allowed_set_is_refused_with_its_line() {
    let text = front(
        &[
            "name: ops",
            "description: Does a thing.",
            "license: Apache-2.0",
            "compatibility: anything",
            "metadata:",
            "  version: \"1.2.3\"",
        ],
        "",
    );

    assert_eq!(
        ops(&text),
        [at(
            OPS,
            Some(5),
            Problem::UnknownKey("compatibility".to_owned())
        )]
    );
}

#[test]
fn any_key_inside_the_metadata_block_is_allowed() {
    let text = front(
        &[
            "name: ops",
            "description: Does a thing.",
            "license: Apache-2.0",
            "metadata:",
            "  version: \"1.2.3\"",
            "  author: naharoo",
            "  homepage: somewhere",
        ],
        "",
    );

    assert_eq!(ops(&text), []);
}

#[test]
fn comments_and_blank_lines_in_the_frontmatter_are_ignored() {
    let text = front(
        &[
            "# the name",
            "name: ops",
            "",
            "description: Does a thing.",
            "license: Apache-2.0",
            "metadata:",
            "  # the version",
            "  version: \"1.2.3\"",
        ],
        "",
    );

    assert_eq!(ops(&text), []);
}

#[test]
fn double_quoted_single_quoted_and_plain_values_read_alike() {
    let double = front(
        &[
            "name: \"ops\"",
            "description: \"Say \\\"hi\\\": a colon, too.\"",
            "license: \"Apache-2.0\"",
            "metadata:",
            "  version: \"1.2.3\"",
        ],
        "",
    );
    let single = front(
        &[
            "name: 'ops'",
            "description: 'it''s fine'",
            "license: 'Apache-2.0'",
            "metadata:",
            "  version: \"1.2.3\"",
        ],
        "",
    );
    let plain = front(
        &[
            "name: ops",
            "description: Does a thing and more.",
            "license: Apache-2.0",
            "metadata:",
            "  version: \"1.2.3\"",
        ],
        "",
    );

    assert_eq!(ops(&double), []);
    assert_eq!(ops(&single), []);
    assert_eq!(ops(&plain), []);
}

#[test]
fn an_escaped_quote_and_a_doubled_quote_count_as_one_character_each() {
    let quoted = format!("\"{}\\\"\"", "a".repeat(1023));
    let doubled = format!("'{}'''", "a".repeat(1023));

    assert_eq!(
        ops(&md("ops", &quoted, "Apache-2.0", VERSION, "")),
        [],
        "1023 letters and one escaped quote are 1024 characters"
    );
    assert_eq!(
        ops(&md("ops", &doubled, "Apache-2.0", VERSION, "")),
        [],
        "1023 letters and one doubled quote are 1024 characters"
    );
}

// ---- the frontmatter's shape

#[test]
fn an_indented_line_after_the_metadata_block_has_left_it_and_is_refused() {
    let text = front(
        &[
            "name: ops",
            "description: Does a thing.",
            "metadata:",
            "  version: \"1.2.3\"",
            "license: Apache-2.0",
            "  stray: 1",
        ],
        "",
    );

    assert_eq!(ops(&text), [at(OPS, Some(7), Problem::MalformedLine)]);
}

#[test]
fn text_after_the_closing_quote_of_a_value_is_refused() {
    for value in ["\"a\" b", "\"a\" \"b\"", "'a' b"] {
        assert_eq!(
            ops(&with_description(&format!(" {value}"))),
            [
                at(OPS, Some(3), Problem::MalformedLine),
                at(OPS, None, Problem::MissingKey("description")),
            ],
            "{value:?}"
        );
    }
}

#[test]
fn a_backslash_that_ends_a_double_quoted_value_is_refused() {
    assert_eq!(
        ops(&with_description(" \"abc\\")),
        [
            at(OPS, Some(3), Problem::MalformedLine),
            at(OPS, None, Problem::MissingKey("description")),
        ]
    );
}

#[test]
fn an_escaped_backslash_counts_as_one_character() {
    let quoted = format!("\"{}\\\\\"", "a".repeat(1023));

    assert_eq!(
        ops(&md("ops", &quoted, "Apache-2.0", VERSION, "")),
        [],
        "1023 letters and one escaped backslash are 1024 characters"
    );
}

#[test]
fn a_key_must_be_followed_by_a_space_or_end_the_line() {
    assert_eq!(
        ops(&with_description("Does a thing.")),
        [
            at(OPS, Some(3), Problem::MalformedLine),
            at(OPS, None, Problem::MissingKey("description")),
        ]
    );
}

#[test]
fn a_key_that_holds_whitespace_is_malformed_and_not_an_unknown_key() {
    let text = front(
        &[
            "name: ops",
            "description: Does a thing.",
            "my key: v",
            "license: Apache-2.0",
            "metadata:",
            "  version: \"1.2.3\"",
        ],
        "",
    );

    assert_eq!(ops(&text), [at(OPS, Some(4), Problem::MalformedLine)]);
}

#[test]
fn every_block_scalar_header_is_refused_with_its_key() {
    for header in ["|", ">", "|-", ">-", "|+", ">+"] {
        assert_eq!(
            ops(&with_description(&format!(" {header}"))),
            [
                at(OPS, Some(3), Problem::BlockScalar("description".to_owned())),
                at(OPS, None, Problem::MissingKey("description")),
            ],
            "{header}"
        );
    }
}

#[test]
fn a_byte_order_mark_before_the_fence_is_no_frontmatter() {
    assert_eq!(
        ops(&format!("\u{feff}{}", valid("ops"))),
        [at(OPS, Some(1), Problem::NoFrontmatter)]
    );
}

#[test]
fn carriage_return_line_endings_are_accepted() {
    assert_eq!(ops(&valid("ops").replace('\n', "\r\n")), []);
}

// ---- what YAML would refuse

fn with_description(value: &str) -> String {
    front(
        &[
            "name: ops",
            &format!("description:{value}"),
            "license: Apache-2.0",
            "metadata:",
            "  version: \"1.2.3\"",
        ],
        "",
    )
}

fn plain(key: &str, fault: PlainFault) -> Problem {
    Problem::PlainScalar {
        key: key.to_owned(),
        fault,
    }
}

#[test]
fn a_plain_value_with_a_colon_and_a_space_or_ending_in_a_colon_is_refused() {
    for value in ["Does a thing: and more.", "Does a thing:", "a: b: c"] {
        assert_eq!(
            ops(&with_description(&format!(" {value}"))),
            [
                at(OPS, Some(3), plain("description", PlainFault::ColonSpace)),
                at(OPS, None, Problem::MissingKey("description")),
            ],
            "{value:?}"
        );
    }
}

#[test]
fn a_plain_value_with_a_space_and_a_hash_is_refused() {
    for value in [" Does a thing # note", " #note", " a #b"] {
        assert_eq!(
            ops(&with_description(value)),
            [
                at(OPS, Some(3), plain("description", PlainFault::SpaceHash)),
                at(OPS, None, Problem::MissingKey("description")),
            ],
            "{value:?}"
        );
    }
}

#[test]
fn a_plain_value_starting_with_a_yaml_indicator_is_refused_naming_it() {
    for indicator in ['[', '{', '*', '&', '!', '%', '@', '`', '|', '>'] {
        assert_eq!(
            ops(&with_description(&format!(" {indicator}a"))),
            [
                at(
                    OPS,
                    Some(3),
                    plain("description", PlainFault::Indicator(indicator))
                ),
                at(OPS, None, Problem::MissingKey("description")),
            ],
            "{indicator}"
        );
    }
}

#[test]
fn a_plain_value_that_yaml_reads_as_one_string_is_accepted() {
    for value in [
        "Does a thing.",
        "see http://x/y#frag",
        "a:b",
        "100% sure",
        "uses [brackets] inside",
        "say 'hi' and \"hi\"",
        "a#b",
        "-dash",
    ] {
        assert_eq!(
            ops(&with_description(&format!(" {value}"))),
            [],
            "{value:?}"
        );
    }
}

#[test]
fn a_plain_metadata_value_is_held_to_the_same_rule() {
    let text = front(
        &[
            "name: ops",
            "description: Does a thing.",
            "license: Apache-2.0",
            "metadata:",
            "  version: \"1.2.3\"",
            "  author: a: b",
        ],
        "",
    );

    assert_eq!(
        ops(&text),
        [at(OPS, Some(7), plain("author", PlainFault::ColonSpace))]
    );
}

#[test]
fn a_quoted_value_may_hold_what_a_plain_one_may_not() {
    for value in [
        " \"Does a thing: and more.\"",
        " \"a # b\"",
        " '[a] {b} *c'",
    ] {
        assert_eq!(ops(&with_description(value)), [], "{value:?}");
    }
}

#[test]
fn a_tab_in_the_indentation_of_a_frontmatter_line_is_refused() {
    for (indent, expected) in [("\t", 6), (" \t", 6), ("\t ", 6)] {
        let text = front(
            &[
                "name: ops",
                "description: Does a thing.",
                "license: Apache-2.0",
                "metadata:",
                &format!("{indent}version: \"1.2.3\""),
            ],
            "",
        );

        assert_eq!(
            ops(&text),
            [
                at(OPS, Some(expected), Problem::TabIndentation),
                at(OPS, None, Problem::MissingKey("metadata.version")),
            ],
            "{indent:?}"
        );
    }
}

#[test]
fn a_tab_before_a_top_level_key_is_refused() {
    let text = front(
        &[
            "\tname: ops",
            "description: Does a thing.",
            "license: Apache-2.0",
            "metadata:",
            "  version: \"1.2.3\"",
        ],
        "",
    );

    assert_eq!(
        ops(&text),
        [
            at(OPS, Some(2), Problem::TabIndentation),
            at(OPS, None, Problem::MissingKey("name")),
        ]
    );
}

#[test]
fn an_escape_of_a_double_quoted_value_other_than_a_quote_or_a_backslash_is_refused() {
    for (value, escape) in [
        ("a\\nb", 'n'),
        ("\\u0041", 'u'),
        ("a\\ b", ' '),
        ("\\'", '\''),
    ] {
        assert_eq!(
            ops(&with_description(&format!(" \"{value}\""))),
            [
                at(OPS, Some(3), Problem::UnknownEscape(escape)),
                at(OPS, None, Problem::MissingKey("description")),
            ],
            "{value:?}"
        );
    }
}

#[test]
fn a_map_nested_below_the_metadata_keys_does_not_satisfy_metadata_version() {
    let text = front(
        &[
            "name: ops",
            "description: Does a thing.",
            "license: Apache-2.0",
            "metadata:",
            "  extra:",
            "    version: \"1.2.3\"",
        ],
        "",
    );

    assert_eq!(
        ops(&text),
        [
            at(OPS, Some(7), Problem::NestedMetadata("version".to_owned())),
            at(OPS, None, Problem::MissingKey("metadata.version")),
        ]
    );
}

#[test]
fn a_nested_version_does_not_replace_the_metadata_version_beside_it() {
    let text = front(
        &[
            "name: ops",
            "description: Does a thing.",
            "license: Apache-2.0",
            "metadata:",
            "  version: \"1.2.3\"",
            "  extra:",
            "    version: \"9.9.9\"",
        ],
        "",
    );

    assert_eq!(
        ops(&text),
        [at(
            OPS,
            Some(8),
            Problem::NestedMetadata("version".to_owned())
        )]
    );
}

#[test]
fn a_metadata_key_indented_less_than_the_first_one_is_refused() {
    let text = front(
        &[
            "name: ops",
            "description: Does a thing.",
            "license: Apache-2.0",
            "metadata:",
            "    version: \"1.2.3\"",
            "  author: naharoo",
        ],
        "",
    );

    assert_eq!(ops(&text), [at(OPS, Some(7), Problem::MalformedLine)]);
}

#[test]
fn a_metadata_block_indented_by_four_spaces_throughout_is_accepted() {
    let text = front(
        &[
            "name: ops",
            "description: Does a thing.",
            "license: Apache-2.0",
            "metadata:",
            "    version: \"1.2.3\"",
            "    author: naharoo",
        ],
        "",
    );

    assert_eq!(ops(&text), []);
}

#[test]
fn the_messages_of_what_yaml_would_refuse_say_how_to_write_it() {
    let messages = [
        (
            plain("description", PlainFault::ColonSpace),
            "`description` is a plain value containing a `:` that ends it or is followed by a space; double-quote the value",
        ),
        (
            plain("description", PlainFault::SpaceHash),
            "`description` is a plain value containing ` #`, which YAML reads as a comment; double-quote the value",
        ),
        (
            plain("description", PlainFault::Indicator('[')),
            "`description` is a plain value starting with the indicator `[`; double-quote the value",
        ),
        (
            Problem::TabIndentation,
            "frontmatter line is indented with a tab; YAML allows only spaces",
        ),
        (
            Problem::UnknownEscape('n'),
            "double-quoted value has the escape `\\n`; only `\\\"` and `\\\\` are accepted",
        ),
        (
            Problem::NestedMetadata("version".to_owned()),
            "`version` is nested more than one level under metadata; metadata holds flat `key: value` lines",
        ),
    ];

    for (problem, message) in messages {
        assert_eq!(problem.to_string(), message);
    }
}

// ---- name

#[test]
fn a_name_that_differs_from_its_directory_is_reported_with_its_line() {
    assert_eq!(
        ops(&valid("other")),
        [at(
            OPS,
            Some(2),
            Problem::NameDirectoryMismatch {
                name: "other".to_owned(),
                directory: "ops".to_owned()
            }
        )]
    );
}

#[test]
fn a_missing_name_is_reported() {
    let text = front(
        &[
            "description: Does a thing.",
            "license: Apache-2.0",
            "metadata:",
            "  version: \"1.2.3\"",
        ],
        "",
    );

    assert_eq!(ops(&text), [at(OPS, None, Problem::MissingKey("name"))]);
}

#[test]
fn names_that_are_not_lowercase_hyphenated_words_are_refused_one_at_a_time() {
    for name in [
        "Ops", "ops_ex", "-ops", "ops-", "op--s", "o ps", "ö", "\"\"",
    ] {
        let file = format!("skills/{name}/SKILL.md");
        let text = md(name, "Does a thing.", "Apache-2.0", VERSION, "");
        let name_in_file = name.trim_matches('"');
        let expected = at(&file, Some(2), Problem::BadName(name_in_file.to_owned()));

        let violations = only_problem(&[(&file, &text)]);

        assert!(
            violations.contains(&expected),
            "{name:?} must be refused as a name, got {violations:?}"
        );
    }
}

#[test]
fn names_of_letters_digits_and_single_hyphens_are_accepted() {
    for name in ["a", "ops", "ostrel-ops", "a1-b2", "0-9", "x9"] {
        let file = format!("skills/{name}/SKILL.md");
        assert_eq!(
            only_problem(&[(&file, &valid(name))]),
            [],
            "{name:?} must be accepted"
        );
    }
}

#[test]
fn a_name_of_exactly_sixty_four_characters_is_accepted() {
    let name = "a".repeat(64);
    let file = format!("skills/{name}/SKILL.md");

    assert_eq!(only_problem(&[(&file, &valid(&name))]), []);
}

#[test]
fn a_name_of_sixty_five_characters_is_refused_with_its_length() {
    let name = "a".repeat(65);
    let file = format!("skills/{name}/SKILL.md");

    assert_eq!(
        only_problem(&[(&file, &valid(&name))]),
        [at(&file, Some(2), Problem::NameTooLong(65))]
    );
}

// ---- description

#[test]
fn a_missing_description_is_reported() {
    let text = front(
        &[
            "name: ops",
            "license: Apache-2.0",
            "metadata:",
            "  version: \"1.2.3\"",
        ],
        "",
    );

    assert_eq!(
        ops(&text),
        [at(OPS, None, Problem::MissingKey("description"))]
    );
}

#[test]
fn an_empty_description_is_refused_in_each_spelling() {
    for empty in ["", "\"\"", "''", "   ", "\"   \"", "'   '", "\" \t \""] {
        assert_eq!(
            ops(&md("ops", empty, "Apache-2.0", VERSION, "")),
            [at(OPS, Some(3), Problem::EmptyDescription)],
            "{empty:?}"
        );
    }
}

#[test]
fn a_description_of_exactly_1024_characters_is_accepted() {
    assert_eq!(
        ops(&md("ops", &"d".repeat(1024), "Apache-2.0", VERSION, "")),
        []
    );
}

#[test]
fn a_description_of_1025_characters_is_refused_with_its_length() {
    assert_eq!(
        ops(&md("ops", &"d".repeat(1025), "Apache-2.0", VERSION, "")),
        [at(OPS, Some(3), Problem::DescriptionTooLong(1025))]
    );
}

#[test]
fn the_description_limit_counts_characters_and_not_bytes() {
    assert_eq!(
        ops(&md("ops", &"é".repeat(1024), "Apache-2.0", VERSION, "")),
        []
    );
    assert_eq!(
        ops(&md("ops", &"é".repeat(1025), "Apache-2.0", VERSION, "")),
        [at(OPS, Some(3), Problem::DescriptionTooLong(1025))]
    );
}

// ---- license

#[test]
fn another_license_is_refused_with_its_line() {
    assert_eq!(
        ops(&md("ops", "Does a thing.", "MIT", VERSION, "")),
        [at(OPS, Some(4), Problem::WrongLicense("MIT".to_owned()))]
    );
}

#[test]
fn a_license_that_only_starts_with_the_right_one_is_refused() {
    assert_eq!(
        ops(&md(
            "ops",
            "Does a thing.",
            "Apache-2.0 OR MIT",
            VERSION,
            ""
        )),
        [at(
            OPS,
            Some(4),
            Problem::WrongLicense("Apache-2.0 OR MIT".to_owned())
        )]
    );
}

#[test]
fn a_missing_license_is_reported() {
    let text = front(
        &[
            "name: ops",
            "description: Does a thing.",
            "metadata:",
            "  version: \"1.2.3\"",
        ],
        "",
    );

    assert_eq!(ops(&text), [at(OPS, None, Problem::MissingKey("license"))]);
}

// ---- metadata.version

#[test]
fn a_skill_without_a_metadata_block_misses_its_version() {
    let text = front(
        &[
            "name: ops",
            "description: Does a thing.",
            "license: Apache-2.0",
        ],
        "",
    );

    assert_eq!(
        ops(&text),
        [at(OPS, None, Problem::MissingKey("metadata.version"))]
    );
}

#[test]
fn a_metadata_block_without_a_version_misses_its_version() {
    let text = front(
        &[
            "name: ops",
            "description: Does a thing.",
            "license: Apache-2.0",
            "metadata:",
            "  author: naharoo",
        ],
        "",
    );

    assert_eq!(
        ops(&text),
        [at(OPS, None, Problem::MissingKey("metadata.version"))]
    );
}

#[test]
fn a_version_other_than_the_workspace_version_is_refused_with_both() {
    assert_eq!(
        ops(&md("ops", "Does a thing.", "Apache-2.0", "1.2.4", "")),
        [at(
            OPS,
            Some(6),
            Problem::WrongVersion {
                found: "1.2.4".to_owned(),
                expected: VERSION.to_owned()
            }
        )]
    );
}

// ---- length

fn lines_of(total: usize) -> String {
    let head = valid("ops");
    let used = head.lines().count();
    format!("{head}{}", "line\n".repeat(total - used))
}

#[test]
fn a_skill_file_of_exactly_500_lines_is_accepted() {
    let text = lines_of(500);
    assert_eq!(text.lines().count(), 500);

    assert_eq!(ops(&text), []);
}

#[test]
fn a_skill_file_of_501_lines_is_refused_at_its_501st_line() {
    let text = lines_of(501);
    assert_eq!(text.lines().count(), 501);

    assert_eq!(ops(&text), [at(OPS, Some(501), Problem::TooLong)]);
}

#[test]
fn only_the_skill_file_has_a_line_limit() {
    let long = "line\n".repeat(600);

    assert_eq!(
        only_problem(&[(OPS, &valid("ops")), ("skills/ops/references/a.md", &long)]),
        []
    );
}

// ---- versions named in the text

fn with_body(body: &str) -> String {
    md("ops", "Does a thing.", "Apache-2.0", VERSION, body)
}

fn body_line(skill: &str) -> usize {
    skill.lines().count()
}

#[test]
fn the_workspace_version_in_each_form_is_accepted_in_a_skill_file() {
    let body = "**Written for Ostrel v1.2.3.**\n\
        https://raw.githubusercontent.com/naharoo/ostrel/v1.2.3/docs/a.md\n";

    assert_eq!(ops(&with_body(body)), []);
}

#[test]
fn a_pinned_url_naming_another_version_is_refused_with_its_line() {
    let text = with_body("see https://raw.githubusercontent.com/naharoo/ostrel/v1.2.2/docs/a.md\n");

    assert_eq!(
        ops(&text),
        [at(
            OPS,
            Some(body_line(&text)),
            Problem::StaleVersion {
                occurrence: "naharoo/ostrel/v1.2.2".to_owned(),
                expected: VERSION.to_owned()
            }
        )]
    );
}

#[test]
fn a_sentence_naming_another_version_is_refused() {
    let text = with_body("**Written for Ostrel v1.2.2.**\n");

    assert_eq!(
        ops(&text),
        [at(
            OPS,
            Some(body_line(&text)),
            Problem::StaleVersion {
                occurrence: "Ostrel v1.2.2".to_owned(),
                expected: VERSION.to_owned()
            }
        )]
    );
}

#[test]
fn an_image_tag_naming_another_version_is_refused() {
    let text = with_body("image: ghcr.io/naharoo/ostrel:1.2.2\n");

    assert_eq!(
        ops(&text),
        [at(
            OPS,
            Some(body_line(&text)),
            Problem::UnmovableVersion {
                occurrence: "naharoo/ostrel:1.2.2".to_owned()
            }
        )]
    );
}

#[test]
fn a_version_that_only_differs_by_a_longer_core_is_refused() {
    let text = with_body("Ostrel v1.2.30 and Ostrel v11.2.3\n");

    let violations = ops(&text);

    assert_eq!(violations.len(), 3, "{violations:?}");
    assert!(violations.contains(&at(
        OPS,
        Some(body_line(&text)),
        Problem::SeveralVersionsOnALine
    )));
}

#[test]
fn a_prerelease_workspace_version_is_matched_whole() {
    let rc = "1.2.3-rc.1";
    let good = md(
        "ops",
        "Does a thing.",
        "Apache-2.0",
        rc,
        "**Written for Ostrel v1.2.3-rc.1.**\n",
    );
    let bare = md(
        "ops",
        "Does a thing.",
        "Apache-2.0",
        rc,
        "**Written for Ostrel v1.2.3.**\n",
    );
    let check_at = |text: &str| {
        check(rc, &tree(&[(OPS, text)]))
            .violations
            .into_iter()
            .map(|v| v.problem)
            .collect::<Vec<_>>()
    };

    assert_eq!(check_at(&good), []);
    assert_eq!(
        check_at(&bare),
        [Problem::StaleVersion {
            occurrence: "Ostrel v1.2.3".to_owned(),
            expected: rc.to_owned()
        }]
    );
}

#[test]
fn text_that_only_looks_like_a_version_is_not_one() {
    let body = "Ostrel v1.2 and Ostrel vX.Y.Z and Ostrel version 9.9.9\n\
        ghcr.io/naharoo/ostrel:X.Y.Z and naharoo/ostrel/vX.Y.Z/\n";

    assert_eq!(ops(&with_body(body)), []);
}

#[test]
fn a_version_in_a_reference_is_refused_even_when_it_is_the_workspace_version() {
    assert_eq!(
        only_problem(&[
            (OPS, &valid("ops")),
            (
                "skills/ops/references/a.md",
                "# A\n\nWritten for Ostrel v1.2.3.\n"
            ),
        ]),
        [at(
            "skills/ops/references/a.md",
            Some(3),
            Problem::VersionOutsideSkillFile {
                occurrence: "Ostrel v1.2.3".to_owned()
            }
        )]
    );
}

#[test]
fn a_version_in_an_asset_or_in_the_evals_file_is_refused() {
    assert_eq!(
        only_problem(&[
            (OPS, &valid("ops")),
            ("skills/ops/assets/x.proto", "// naharoo/ostrel/v1.2.3/x\n"),
            ("skills/EVALS.md", "Ostrel v1.2.3\n"),
        ]),
        [
            at(
                "skills/EVALS.md",
                Some(1),
                Problem::VersionOutsideSkillFile {
                    occurrence: "Ostrel v1.2.3".to_owned()
                }
            ),
            at(
                "skills/ops/assets/x.proto",
                Some(1),
                Problem::VersionOutsideSkillFile {
                    occurrence: "naharoo/ostrel/v1.2.3".to_owned()
                }
            ),
        ]
    );
}

#[test]
fn a_skill_file_below_the_skill_root_is_refused_wherever_it_sits() {
    for nested in [
        "skills/ops/references/SKILL.md",
        "skills/ops/references/deep/SKILL.md",
    ] {
        assert_eq!(
            only_problem(&[(OPS, &valid("ops")), (nested, "# nested\n")]),
            [at(nested, None, Problem::NestedSkillFile)],
            "{nested}"
        );
    }
}

#[test]
fn a_nested_skill_file_message_says_why() {
    assert_eq!(
        Problem::NestedSkillFile.to_string(),
        "is a SKILL.md below the root of its skill; an installer would install it as a second, unchecked skill"
    );
}

#[test]
fn a_skill_file_nested_below_the_skill_root_is_not_the_skill_file() {
    assert_eq!(
        only_problem(&[
            (OPS, &valid("ops")),
            ("skills/ops/references/SKILL.md", "Ostrel v1.2.3\n"),
        ]),
        [
            at(
                "skills/ops/references/SKILL.md",
                Some(1),
                Problem::VersionOutsideSkillFile {
                    occurrence: "Ostrel v1.2.3".to_owned()
                }
            ),
            at(
                "skills/ops/references/SKILL.md",
                None,
                Problem::NestedSkillFile
            ),
        ]
    );
}

#[test]
fn two_version_occurrences_on_one_line_are_refused_once_for_the_line() {
    let text = with_body(
        "**Written for Ostrel v1.2.3.** and naharoo/ostrel/v1.2.3/\n**Written for Ostrel v1.2.3.**\n",
    );

    assert_eq!(
        ops(&text),
        [at(
            OPS,
            Some(body_line(&text) - 1),
            Problem::SeveralVersionsOnALine
        )]
    );
}

#[test]
fn the_same_form_twice_on_one_line_is_also_refused() {
    let text = with_body("**Written for Ostrel v1.2.3.** **Written for Ostrel v1.2.3.**\n");

    assert_eq!(
        ops(&text),
        [at(
            OPS,
            Some(body_line(&text)),
            Problem::SeveralVersionsOnALine
        )]
    );
}

// ---- versions only in the forms the release moves

fn unmovable(occurrence: &str, line: usize) -> (String, Option<usize>, Problem) {
    at(
        OPS,
        Some(line),
        Problem::UnmovableVersion {
            occurrence: occurrence.to_owned(),
        },
    )
}

#[test]
fn the_guard_accepts_exactly_the_forms_the_release_moves_in_a_skill() {
    let tsv = include_str!("../../scripts/version-lines.tsv");
    let rows: BTreeSet<&str> = tsv
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.split_once('\t'))
        .filter(|(file, _)| file.starts_with("skills/"))
        .map(|(_, template)| template)
        .collect();

    assert_eq!(rows, BTreeSet::from(MOVABLE_FORMS));
}

#[test]
fn the_workspace_version_in_each_movable_form_is_accepted_in_a_skill_file() {
    let body = "**Written for Ostrel v1.2.3.**\n\
        https://raw.githubusercontent.com/naharoo/ostrel/v1.2.3/docs/a.md\n\
        `https://raw.githubusercontent.com/naharoo/ostrel/v1.2.3/docs/b.md`\n";

    assert_eq!(ops(&with_body(body)), []);
}

#[test]
fn a_version_in_a_form_the_release_does_not_move_is_refused_with_its_line() {
    for (body, occurrence) in [
        (
            "image ghcr.io/naharoo/ostrel:1.2.3 runs\n",
            "naharoo/ostrel:1.2.3",
        ),
        ("written since Ostrel v1.2.3\n", "Ostrel v1.2.3"),
        ("Written for Ostrel v1.2.3.\n", "Ostrel v1.2.3"),
        ("**Written for Ostrel v1.2.3**\n", "Ostrel v1.2.3"),
        (
            "https://raw.githubusercontent.com/naharoo/ostrel/v1.2.3\n",
            "naharoo/ostrel/v1.2.3",
        ),
        (
            "https://raw.githubusercontent.com/naharoo/ostrel/1.2.3/docs/a.md\n",
            "naharoo/ostrel/1.2.3",
        ),
    ] {
        let text = with_body(body);

        assert_eq!(
            ops(&text),
            [unmovable(occurrence, body_line(&text))],
            "{body:?}"
        );
    }
}

#[test]
fn an_unmovable_form_naming_another_version_is_refused_as_unmovable() {
    let text = with_body("image ghcr.io/naharoo/ostrel:1.2.2 runs\n");

    assert_eq!(
        ops(&text),
        [unmovable("naharoo/ostrel:1.2.2", body_line(&text))]
    );
}

#[test]
fn a_movable_form_naming_another_version_is_stale() {
    let text = with_body("**Written for Ostrel v1.2.2.**\n");

    assert_eq!(
        ops(&text),
        [at(
            OPS,
            Some(body_line(&text)),
            Problem::StaleVersion {
                occurrence: "Ostrel v1.2.2".to_owned(),
                expected: VERSION.to_owned()
            }
        )]
    );
}

#[test]
fn an_unmovable_version_message_names_the_movable_forms() {
    assert_eq!(
        Problem::UnmovableVersion {
            occurrence: "Ostrel v1.0.0".to_owned()
        }
        .to_string(),
        "`Ostrel v1.0.0` is a version the release does not move; a SKILL.md names a version only as `  version: \"X.Y.Z\"`, `**Written for Ostrel vX.Y.Z.**` or `naharoo/ostrel/vX.Y.Z/`"
    );
}

fn with_version_line(line: &str) -> String {
    front(
        &[
            "name: ops",
            "description: Does a thing.",
            "license: Apache-2.0",
            "metadata:",
            line,
        ],
        "",
    )
}

#[test]
fn a_metadata_version_not_written_as_the_release_moves_it_is_refused() {
    for line in ["  version: '1.2.3'", "  version: 1.2.3"] {
        assert_eq!(
            ops(&with_version_line(line)),
            [at(
                OPS,
                Some(6),
                Problem::MetadataVersionNotMovable {
                    expected: VERSION.to_owned()
                }
            )],
            "{line:?}"
        );
    }
}

#[test]
fn a_metadata_version_in_the_movable_form_is_accepted() {
    assert_eq!(ops(&with_version_line("  version: \"1.2.3\"")), []);
}

#[test]
fn a_metadata_version_message_names_the_movable_form() {
    assert_eq!(
        Problem::MetadataVersionNotMovable {
            expected: "1.2.3".to_owned()
        }
        .to_string(),
        "metadata.version must be written as `  version: \"1.2.3\"` (two spaces, double quotes), the only form the release moves"
    );
}

// ---- links that stay inside the skill

fn linking(target: &str) -> Vec<(String, Option<usize>, Problem)> {
    only_problem(&[
        (OPS, &valid("ops")),
        (
            "skills/ops/references/a.md",
            &format!("# A\n\nsee [x]({target})\n"),
        ),
    ])
}

fn escaping(target: &str) -> (String, Option<usize>, Problem) {
    at(
        "skills/ops/references/a.md",
        Some(3),
        Problem::LeavesSkill(target.to_owned()),
    )
}

#[test]
fn links_that_resolve_inside_the_skill_directory_are_accepted() {
    for target in [
        "b.md",
        "./b.md",
        "../SKILL.md",
        "../assets/x.proto",
        "b.md#anchor",
        "#anchor",
        "sub/../b.md",
        "<b.md>",
        "?q",
        "https://example.com/x",
        "mailto:someone@example.com",
    ] {
        assert_eq!(linking(target), [], "{target}");
    }
}

#[test]
fn a_link_that_climbs_out_of_the_skill_directory_is_refused_with_its_line() {
    for target in [
        "../../x.md",
        "../../ops/SKILL.md",
        "../../../docs/guide.md",
        "../../x.md#a",
        "%2E%2E/%2E%2E/x.md",
    ] {
        assert_eq!(linking(target), [escaping(target)], "{target}");
    }
}

#[test]
fn a_link_from_the_skill_file_to_a_sibling_skill_is_refused() {
    let text = format!("{}see [o](../dev/SKILL.md)\n", valid("ops"));

    assert_eq!(
        ops(&text),
        [at(
            OPS,
            Some(text.lines().count()),
            Problem::LeavesSkill("../dev/SKILL.md".to_owned())
        )]
    );
}

#[test]
fn an_absolute_link_is_refused() {
    for target in ["/docs/guide.md", "/etc/passwd", "//host/x"] {
        assert_eq!(linking(target), [escaping(target)], "{target}");
    }
}

#[test]
fn a_link_inside_a_code_fence_or_a_code_span_is_not_a_link() {
    let text = "# A\n\n```\n[x](../../x.md)\n```\n\nand `[y](../../y.md)`\n";

    assert_eq!(
        only_problem(&[(OPS, &valid("ops")), ("skills/ops/references/a.md", text)]),
        []
    );
}

fn in_reference(text: &str) -> Vec<(String, Option<usize>, Problem)> {
    only_problem(&[
        (OPS, &valid("ops")),
        ("skills/ops/references/a.md", &format!("# A\n\n{text}\n")),
    ])
}

#[test]
fn a_reference_style_definition_that_climbs_out_of_the_skill_is_refused_with_its_line() {
    for (text, target) in [
        ("[x]: ../../x.md", "../../x.md"),
        ("[x]:   ../../x.md", "../../x.md"),
        ("[x]: <../../x.md>", "../../x.md"),
        ("[x]: ../../x.md \"a title\"", "../../x.md"),
        ("   [Some Label]: ../../x.md#a", "../../x.md#a"),
        ("[x]: /etc/passwd", "/etc/passwd"),
    ] {
        assert_eq!(in_reference(text), [escaping(target)], "{text:?}");
    }
}

#[test]
fn a_reference_style_definition_whose_target_is_on_the_next_line_is_refused_at_the_target() {
    assert_eq!(
        in_reference("[x]:\n    ../../x.md"),
        [at(
            "skills/ops/references/a.md",
            Some(4),
            Problem::LeavesSkill("../../x.md".to_owned())
        )]
    );
}

#[test]
fn a_reference_style_definition_inside_the_skill_or_outside_the_repository_is_accepted() {
    for text in [
        "[x]: b.md",
        "[x]: ../SKILL.md#top",
        "[x]: #anchor",
        "[x]: https://example.com/x",
        "[x]: mailto:someone@example.com",
    ] {
        assert_eq!(in_reference(text), [], "{text:?}");
    }
}

#[test]
fn what_is_not_a_reference_definition_is_not_checked_as_one() {
    for text in [
        "[^1]: ../../x.md",
        "    [x]: ../../x.md",
        "text [x]: ../../x.md",
        "[x] ../../x.md",
    ] {
        assert_eq!(in_reference(text), [], "{text:?}");
    }
}

#[test]
fn an_html_href_or_src_that_climbs_out_of_the_skill_is_refused_with_its_line() {
    for (text, target) in [
        ("<a href=\"../../x.md\">x</a>", "../../x.md"),
        ("<a href='../../x.md'>x</a>", "../../x.md"),
        ("<a HREF=\"../../x.md\">x</a>", "../../x.md"),
        ("<a href=../../x.md>x</a>", "../../x.md"),
        ("<a class=\"c\" href=\"/abs.md\">x</a>", "/abs.md"),
        ("<img src=\"../../x.png\" alt=\"x\">", "../../x.png"),
        ("see <img\tsrc=\"../../x.png\">", "../../x.png"),
    ] {
        assert_eq!(in_reference(text), [escaping(target)], "{text:?}");
    }
}

#[test]
fn an_html_href_or_src_inside_the_skill_or_external_is_accepted() {
    for text in [
        "<a href=\"b.md\">x</a>",
        "<a href=\"#anchor\">x</a>",
        "<a href=\"https://example.com/x\">x</a>",
        "<img src=\"../assets/x.png\">",
        "<span data-src=\"../../x\">x</span>",
    ] {
        assert_eq!(in_reference(text), [], "{text:?}");
    }
}

#[test]
fn definitions_and_attributes_in_a_code_fence_or_a_code_span_are_not_links() {
    let text = "# A\n\n```\n[x]: ../../x.md\n<a href=\"../../x.md\">x</a>\n```\n\n\
        `[y]: ../../y.md` and `<a href=\"../../y.md\">`\n";

    assert_eq!(
        only_problem(&[(OPS, &valid("ops")), ("skills/ops/references/a.md", text)]),
        []
    );
}

#[test]
fn a_definition_and_an_attribute_in_the_skill_file_itself_are_checked() {
    let text = format!(
        "{}[x]: ../../x.md\n<a href=\"../dev/SKILL.md\">x</a>\n",
        valid("ops")
    );
    let lines = text.lines().count();

    assert_eq!(
        ops(&text),
        [
            at(
                OPS,
                Some(lines - 1),
                Problem::LeavesSkill("../../x.md".to_owned())
            ),
            at(
                OPS,
                Some(lines),
                Problem::LeavesSkill("../dev/SKILL.md".to_owned())
            ),
        ]
    );
}

#[test]
fn the_message_of_a_link_that_leaves_the_skill_says_that_code_is_not_checked() {
    assert_eq!(
        Problem::LeavesSkill("../x".to_owned()).to_string(),
        "link ../x leaves the skill directory; an installed skill is copied out of the repository (links in code blocks and code spans are not checked)"
    );
}

#[test]
fn the_link_rule_covers_markdown_only() {
    assert_eq!(
        only_problem(&[
            (OPS, &valid("ops")),
            ("skills/ops/assets/x.proto", "// [x](../../x.md)\n"),
        ]),
        []
    );
}

#[test]
fn the_evals_file_is_contributor_material_and_may_link_anywhere_in_the_repository() {
    assert_eq!(
        only_problem(&[
            (OPS, &valid("ops")),
            ("skills/EVALS.md", "see [g](../docs/GLOSSARY.md)\n"),
        ]),
        []
    );
}

// ---- reporting

#[test]
fn every_violation_of_every_skill_is_reported_together_in_file_and_line_order() {
    let broken = md("dev", "", "MIT", "9.9.9", "[x](/abs)\nOstrel v9.9.9\n");
    let report = check(
        VERSION,
        &tree(&[
            (OPS, &valid("other")),
            ("skills/dev/SKILL.md", &broken),
            ("skills/stray.md", "x\n"),
            ("skills/hollow/references/a.md", "# A\n"),
        ]),
    );
    let seen: Vec<_> = report
        .violations
        .iter()
        .map(|v| (v.file.display().to_string(), v.line))
        .collect();

    assert_eq!(
        seen,
        [
            ("skills/dev/SKILL.md".to_owned(), Some(3)),
            ("skills/dev/SKILL.md".to_owned(), Some(4)),
            ("skills/dev/SKILL.md".to_owned(), Some(6)),
            ("skills/dev/SKILL.md".to_owned(), Some(9)),
            ("skills/dev/SKILL.md".to_owned(), Some(10)),
            ("skills/hollow".to_owned(), None),
            ("skills/ops/SKILL.md".to_owned(), Some(2)),
            ("skills/stray.md".to_owned(), None),
        ]
    );
}

#[test]
fn a_violation_is_printed_as_its_file_its_line_and_its_message() {
    let violation = Violation {
        file: PathBuf::from("skills/ops/SKILL.md"),
        line: Some(4),
        problem: Problem::WrongLicense("MIT".to_owned()),
    };

    assert_eq!(
        violation.to_string(),
        "skills/ops/SKILL.md:4: license is `MIT`; it must be Apache-2.0"
    );
}

#[test]
fn a_violation_without_a_line_is_printed_with_its_file_alone() {
    let violation = Violation {
        file: PathBuf::from("skills/ops"),
        line: None,
        problem: Problem::NoSkillFile,
    };

    assert_eq!(violation.to_string(), "skills/ops: has no SKILL.md");
}

#[test]
fn every_problem_has_its_own_message() {
    let messages = [
        (Problem::NoSkills, "holds no skill directory"),
        (Problem::NoSkillFile, "has no SKILL.md"),
        (
            Problem::StrayFile,
            "is not a skill directory; only EVALS.md may sit directly under skills/",
        ),
        (
            Problem::Symlink,
            "is a symbolic link; an installed skill is copied as plain files",
        ),
        (
            Problem::NoFrontmatter,
            "does not start with a --- frontmatter fence",
        ),
        (
            Problem::UnclosedFrontmatter,
            "the frontmatter fence opened on line 1 is never closed",
        ),
        (
            Problem::MalformedLine,
            "frontmatter line is not `key: value`, an indented `key: value` of metadata, or a comment",
        ),
        (
            Problem::BlockScalar("description".to_owned()),
            "`description` is a block scalar; write the value on one line",
        ),
        (
            Problem::DuplicateKey("name".to_owned()),
            "`name` is set twice",
        ),
        (
            Problem::UnknownKey("x".to_owned()),
            "unknown frontmatter key `x`; the allowed keys are name, description, license, metadata",
        ),
        (Problem::MissingKey("name"), "`name` is missing"),
        (
            Problem::NameDirectoryMismatch {
                name: "a".to_owned(),
                directory: "b".to_owned(),
            },
            "name `a` differs from the directory name `b`",
        ),
        (
            Problem::BadName("A".to_owned()),
            "name `A` is not lowercase letters and digits in groups joined by single hyphens",
        ),
        (
            Problem::NameTooLong(65),
            "name is 65 characters; the limit is 64",
        ),
        (Problem::EmptyDescription, "description is empty"),
        (
            Problem::DescriptionTooLong(1025),
            "description is 1025 characters; the limit is 1024",
        ),
        (
            Problem::WrongLicense("MIT".to_owned()),
            "license is `MIT`; it must be Apache-2.0",
        ),
        (
            Problem::WrongVersion {
                found: "1.0.0".to_owned(),
                expected: "2.0.0".to_owned(),
            },
            "metadata.version is `1.0.0`; the workspace version is 2.0.0",
        ),
        (Problem::TooLong, "SKILL.md is longer than 500 lines"),
        (
            Problem::VersionOutsideSkillFile {
                occurrence: "Ostrel v1.0.0".to_owned(),
            },
            "`Ostrel v1.0.0` carries a version outside a SKILL.md; the release moves only the lines version-lines.tsv names, all in SKILL.md files",
        ),
        (
            Problem::StaleVersion {
                occurrence: "Ostrel v1.0.0".to_owned(),
                expected: "2.0.0".to_owned(),
            },
            "`Ostrel v1.0.0` is not the workspace version 2.0.0",
        ),
        (
            Problem::SeveralVersionsOnALine,
            "more than one version on this line; the release moves only the first of a line",
        ),
        (
            Problem::LeavesSkill("../x".to_owned()),
            "link ../x leaves the skill directory; an installed skill is copied out of the repository (links in code blocks and code spans are not checked)",
        ),
    ];

    for (problem, message) in messages {
        assert_eq!(problem.to_string(), message);
    }
}

#[test]
fn a_clean_report_says_what_was_checked() {
    let report = check(VERSION, &tree(&[(OPS, &valid("ops"))]));

    assert_eq!(
        report.to_string(),
        "1 skill, 1 file: every rule holds at version 1.2.3"
    );
}

#[test]
fn a_clean_report_of_several_skills_pluralises() {
    let report = check(
        VERSION,
        &tree(&[
            (OPS, &valid("ops")),
            ("skills/dev/SKILL.md", &valid("dev")),
            ("skills/dev/references/a.md", "# A\n"),
        ]),
    );

    assert_eq!(
        report.to_string(),
        "2 skills, 3 files: every rule holds at version 1.2.3"
    );
}

#[test]
fn a_failing_report_lists_each_violation_and_counts_them() {
    let report = check(
        VERSION,
        &tree(&[(OPS, &valid("ops")), ("skills/stray.md", "x\n")]),
    );

    assert_eq!(
        report.to_string(),
        "skills/stray.md: is not a skill directory; only EVALS.md may sit directly under skills/\n1 violation"
    );
}

#[test]
fn a_failing_report_of_several_violations_pluralises() {
    let report = check(
        VERSION,
        &tree(&[("skills/a.md", "x\n"), ("skills/b.md", "x\n")]),
    );

    assert!(report.to_string().ends_with("\n3 violations"), "{report}");
}

// ---- the workspace version

#[test]
fn the_workspace_version_is_read_from_the_workspace_package() {
    let manifest = "[workspace]\nmembers = []\n\n[workspace.package]\nversion = \"4.5.6\"\nedition = \"2024\"\n";

    assert_eq!(workspace_version(manifest).as_deref(), Ok("4.5.6"));
}

#[test]
fn a_manifest_without_a_workspace_version_is_refused() {
    assert_eq!(
        workspace_version("[workspace]\nmembers = []\n"),
        Err(VersionError::Absent)
    );
}

#[test]
fn a_workspace_version_that_is_not_a_string_is_refused() {
    assert_eq!(
        workspace_version("[workspace.package]\nversion = 4\n"),
        Err(VersionError::Absent)
    );
}

#[test]
fn a_manifest_that_is_not_toml_is_refused() {
    assert_eq!(workspace_version("= nope"), Err(VersionError::Unreadable));
}

// ---- walking the directory

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("xtask-skills-{}-{name}", std::process::id()));
        drop(fs::remove_dir_all(&root));
        fs::create_dir_all(&root).expect("a scratch directory");
        Self(root)
    }

    fn write(&self, path: &str, text: &str) {
        let target = self.0.join(path);
        fs::create_dir_all(target.parent().expect("a parent")).expect("directories");
        fs::write(target, text).expect("a file");
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.0));
    }
}

#[test]
fn collecting_carries_the_directories_and_the_text_of_every_file_under_skills() {
    let scratch = Scratch::new("collect");
    scratch.write("skills/ops/SKILL.md", "skill");
    scratch.write("skills/ops/references/a.md", "a");
    scratch.write("skills/EVALS.md", "evals");
    scratch.write("elsewhere/b.md", "b");

    let carried = collect(&scratch.0).expect("a walk");

    assert_eq!(
        carried
            .dirs
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>(),
        ["skills", "skills/ops", "skills/ops/references"]
    );
    assert_eq!(
        carried
            .files
            .iter()
            .map(|(p, t)| (p.display().to_string(), t.as_str()))
            .collect::<Vec<_>>(),
        [
            ("skills/EVALS.md".to_owned(), "evals"),
            ("skills/ops/SKILL.md".to_owned(), "skill"),
            ("skills/ops/references/a.md".to_owned(), "a"),
        ]
    );
    assert_eq!(carried.symlinks, BTreeSet::new());
}

#[test]
fn collecting_ignores_the_finders_litter_at_any_depth() {
    let scratch = Scratch::new("litter");
    scratch.write("skills/.DS_Store", "x");
    scratch.write("skills/ops/SKILL.md", "skill");
    scratch.write("skills/ops/references/.DS_Store", "x");

    let carried = collect(&scratch.0).expect("a walk");

    assert_eq!(
        carried
            .files
            .keys()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>(),
        ["skills/ops/SKILL.md"]
    );
}

#[test]
fn a_file_that_is_not_text_is_carried_as_its_lossy_text() {
    let scratch = Scratch::new("binary");
    scratch.write("skills/ops/SKILL.md", "skill");
    fs::write(scratch.0.join("skills/ops/blob.bin"), [0xff, b'a']).expect("a file");

    let carried = collect(&scratch.0).expect("a walk");

    assert_eq!(
        carried
            .files
            .get(Path::new("skills/ops/blob.bin"))
            .map(String::as_str),
        Some("\u{fffd}a")
    );
}

#[cfg(unix)]
#[test]
fn collecting_records_a_symbolic_link_and_never_follows_it() {
    let scratch = Scratch::new("symlink");
    scratch.write("skills/ops/SKILL.md", "skill");
    scratch.write("outside/secret.md", "secret");
    std::os::unix::fs::symlink(
        scratch.0.join("outside"),
        scratch.0.join("skills/ops/linked"),
    )
    .expect("a link");

    let carried = collect(&scratch.0).expect("a walk");

    assert_eq!(
        carried
            .symlinks
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>(),
        ["skills/ops/linked"]
    );
    assert_eq!(
        carried
            .files
            .keys()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>(),
        ["skills/ops/SKILL.md"]
    );
}

#[test]
fn collecting_where_there_is_no_skills_directory_is_an_error() {
    let scratch = Scratch::new("absent");

    assert!(collect(&scratch.0).is_err());
}

// ---- the task

fn repository(name: &str, version: &str, skill: &str) -> Scratch {
    let scratch = Scratch::new(name);
    scratch.write(
        "Cargo.toml",
        &format!("[workspace.package]\nversion = \"{version}\"\n"),
    );
    scratch.write("skills/ops/SKILL.md", skill);
    scratch
}

#[test]
fn the_task_checks_the_skills_against_the_version_of_the_root_manifest() {
    let scratch = repository("task-ok", VERSION, &valid("ops"));

    let report = run(&scratch.0).expect("a report");

    assert_eq!(report.violations, vec![]);
    assert_eq!(report.skills, 1);
}

#[test]
fn the_task_reports_a_skill_that_is_not_at_the_version_of_the_root_manifest() {
    let scratch = repository("task-stale", "1.2.4", &valid("ops"));

    let report = run(&scratch.0).expect("a report");

    assert_eq!(
        report
            .violations
            .iter()
            .map(|v| &v.problem)
            .collect::<Vec<_>>(),
        [&Problem::WrongVersion {
            found: VERSION.to_owned(),
            expected: "1.2.4".to_owned()
        }]
    );
}

#[test]
fn the_task_fails_where_the_root_manifest_cannot_be_read() {
    let scratch = Scratch::new("task-no-manifest");
    scratch.write("skills/ops/SKILL.md", &valid("ops"));

    assert!(run(&scratch.0).is_err());
}

#[test]
fn the_task_fails_where_the_manifest_holds_no_version() {
    let scratch = repository("task-no-version", VERSION, &valid("ops"));
    scratch.write("Cargo.toml", "[workspace]\n");

    let error = run(&scratch.0).expect_err("no version");

    assert!(
        format!("{error:#}").contains("no [workspace.package] version"),
        "{error:#}"
    );
}
