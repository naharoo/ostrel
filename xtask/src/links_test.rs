use std::fs;

use super::*;

fn docs(files: &[(&str, &str)]) -> BTreeMap<PathBuf, String> {
    files
        .iter()
        .map(|(path, text)| (PathBuf::from(path), (*text).to_owned()))
        .collect()
}

fn no_entries() -> BTreeSet<PathBuf> {
    BTreeSet::new()
}

/// The entries of a repository that carries `files`: each file and every directory above it.
fn carrying(files: &[&str]) -> BTreeSet<PathBuf> {
    files
        .iter()
        .flat_map(|file| Path::new(file).ancestors().map(Path::to_path_buf))
        .filter(|path| !path.as_os_str().is_empty())
        .collect()
}

fn targets(markdown: &str) -> Vec<String> {
    links(markdown, &[])
        .into_iter()
        .map(|link| link.target)
        .collect()
}

fn problems(files: &[(&str, &str)]) -> Vec<(String, usize, String, Problem)> {
    check(&docs(files), &no_entries())
        .violations
        .into_iter()
        .map(|v| (v.file.display().to_string(), v.line, v.target, v.problem))
        .collect()
}

#[test]
fn a_link_to_a_file_that_exists_resolves() {
    let report = check(
        &docs(&[("a.md", "see [b](b.md)"), ("b.md", "# B")]),
        &no_entries(),
    );

    assert!(report.is_ok(), "{:?}", report.violations);
    assert_eq!((report.files, report.links), (2, 1));
}

#[test]
fn a_link_to_a_file_that_does_not_exist_is_reported_with_its_file_line_and_target() {
    let found = problems(&[("a.md", "one\n\nsee [b](gone.md)")]);

    assert_eq!(
        found,
        [(
            "a.md".to_owned(),
            3,
            "gone.md".to_owned(),
            Problem::MissingFile
        )]
    );
}

#[test]
fn a_link_resolves_against_the_directory_of_the_file_that_writes_it() {
    let files = [
        ("docs/a.md", "[b](sub/b.md)"),
        ("docs/sub/b.md", "[a](../a.md)"),
    ];
    let found = check(&docs(&files), &no_entries());

    assert_eq!((found.links, found.violations), (2, vec![]));
}

#[test]
fn a_link_that_misses_is_reported_at_the_path_resolved_against_the_directory_of_its_file() {
    let files = [
        ("docs/a.md", "[b](sub/gone.md)"),
        ("docs/sub/b.md", "[a](../gone.md)"),
    ];

    let found = check(&docs(&files), &no_entries());

    let resolved: Vec<_> = found
        .violations
        .iter()
        .map(|v| v.resolved.clone())
        .collect();
    assert_eq!(
        resolved,
        [
            PathBuf::from("docs/sub/gone.md"),
            PathBuf::from("docs/gone.md")
        ]
    );
}

#[test]
fn a_link_through_dot_dot_is_reported_when_the_target_is_not_where_dot_dot_leads() {
    let found = problems(&[("docs/sub/b.md", "[a](../sub/a.md)"), ("docs/a.md", "")]);

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].2, "../sub/a.md");
    assert_eq!(found[0].3, Problem::MissingFile);
}

#[test]
fn a_link_that_climbs_out_of_the_repository_is_reported_as_escaping_it() {
    let found = problems(&[("a.md", "[x](../outside.md)")]);

    assert_eq!(found[0].3, Problem::EscapesRepository);
}

#[test]
fn a_link_with_a_leading_slash_resolves_from_the_repository_root() {
    let files = [("docs/deep/a.md", "[r](/README.md)"), ("README.md", "")];

    assert_eq!(problems(&files), []);
    assert_eq!(
        problems(&[("docs/deep/a.md", "[r](/gone.md)")])[0].3,
        Problem::MissingFile
    );
}

#[test]
fn a_link_to_a_file_or_a_directory_that_is_not_markdown_resolves_through_what_the_repository_carries()
 {
    let files = docs(&[(
        "docs/a.md",
        "[c](../crates/x/src/lib.rs) [d](../crates/x/) [e](../crates/y/) [f](../crates/x/src/gone.rs)",
    )]);

    let found = check(&files, &carrying(&["crates/x/src/lib.rs"]));

    let broken: Vec<_> = found.violations.iter().map(|v| v.target.as_str()).collect();
    assert_eq!(broken, ["../crates/y/", "../crates/x/src/gone.rs"]);
}

#[test]
fn an_anchor_only_link_resolves_against_the_headings_of_its_own_file() {
    assert_eq!(problems(&[("a.md", "# Top\n\n[up](#top)")]), []);
    let found = problems(&[("a.md", "# Top\n\n[up](#bottom)")]);
    assert_eq!(
        found,
        [(
            "a.md".to_owned(),
            3,
            "#bottom".to_owned(),
            Problem::MissingAnchor
        )]
    );
}

#[test]
fn an_anchor_resolves_against_the_headings_of_the_file_it_names() {
    let present = [
        ("a.md", "[b](b.md#second-part)"),
        ("b.md", "# B\n\n## Second part"),
    ];
    let absent = [
        ("a.md", "[b](b.md#third-part)"),
        ("b.md", "# B\n\n## Second part"),
    ];

    assert_eq!(problems(&present), []);
    assert_eq!(problems(&absent)[0].3, Problem::MissingAnchor);
}

#[test]
fn an_anchor_on_a_file_that_does_not_exist_is_reported_as_a_missing_file_and_not_a_missing_anchor()
{
    assert_eq!(
        problems(&[("a.md", "[b](b.md#x)")])[0].3,
        Problem::MissingFile
    );
}

#[test]
fn an_anchor_on_a_file_that_is_not_markdown_is_not_read_but_the_file_must_exist() {
    let files = docs(&[("a.md", "[l](src/lib.rs#L10) [m](src/gone.rs#L10)")]);

    let found = check(&files, &carrying(&["src/lib.rs"]));

    assert_eq!(found.links, 2);
    let broken: Vec<_> = found
        .violations
        .iter()
        .map(|v| (v.target.as_str(), v.problem.clone()))
        .collect();
    assert_eq!(broken, [("src/gone.rs#L10", Problem::MissingFile)]);
}

#[test]
fn an_anchor_is_compared_without_regard_to_case_and_percent_escapes() {
    let files = [
        ("a.md", "[b](b.md#Second-Part) [c](b.md#second%2Dpart)"),
        ("b.md", "## Second part"),
    ];
    let found = check(&docs(&files), &no_entries());

    assert_eq!((found.links, found.violations), (2, vec![]));
}

#[test]
fn an_anchor_that_differs_in_more_than_case_and_escapes_is_reported() {
    let files = [
        (
            "a.md",
            "[b](b.md#Nope) [c](b.md#nope%2Dpart) [d](b.md#second%2Dpar)",
        ),
        ("b.md", "## Second part"),
    ];

    let found = problems(&files);

    let broken: Vec<_> = found.iter().map(|f| (f.2.as_str(), f.3.clone())).collect();
    assert_eq!(
        broken,
        [
            ("b.md#Nope", Problem::MissingAnchor),
            ("b.md#nope%2Dpart", Problem::MissingAnchor),
            ("b.md#second%2Dpar", Problem::MissingAnchor),
        ]
    );
}

#[test]
fn a_percent_escaped_path_resolves_to_the_file_it_spells_and_a_missing_one_is_reported_by_its_spelling()
 {
    let files = [
        ("a.md", "[b](my%20file.md) [c](gone%20file.md)"),
        ("my file.md", ""),
    ];

    let found = check(&docs(&files), &carrying(&["my file.md"]));

    assert_eq!(found.links, 2);
    assert_eq!(found.violations.len(), 1);
    assert_eq!(found.violations[0].target, "gone%20file.md");
    assert_eq!(found.violations[0].resolved, PathBuf::from("gone file.md"));
}

#[test]
fn a_query_on_a_path_is_not_part_of_the_path_and_a_missing_path_is_still_reported() {
    let files = [
        (
            "a.md",
            "[b](b.md?plain=1) [c](gone.md?plain=1) [d](b.md?x=1#nope)",
        ),
        ("b.md", ""),
    ];

    let found = problems(&files);

    let broken: Vec<_> = found.iter().map(|f| (f.2.as_str(), f.3.clone())).collect();
    assert_eq!(
        broken,
        [
            ("gone.md?plain=1", Problem::MissingFile),
            ("b.md?x=1#nope", Problem::MissingAnchor),
        ]
    );
}

#[test]
fn external_links_are_out_of_scope() {
    let text = "[a](https://example.org/x.md) [b](http://example.org) [c](mailto:x@example.org) [d](ftp://h/f)";

    assert_eq!(problems(&[("a.md", text)]), []);
    assert_eq!(check(&docs(&[("a.md", text)]), &no_entries()).links, 0);
}

#[test]
fn a_relative_target_that_holds_a_colon_after_its_first_segment_is_a_link() {
    let found = problems(&[(
        "a.md",
        "[a](dir/a:b.md) [b](./c:d.md) [c](1http://x.md) [d](-x:y.md) [e](x_y:z.md) [f](:x.md)",
    )]);

    let targets: Vec<_> = found.iter().map(|f| f.2.as_str()).collect();
    assert_eq!(
        targets,
        [
            "dir/a:b.md",
            "./c:d.md",
            "1http://x.md",
            "-x:y.md",
            "x_y:z.md",
            ":x.md"
        ]
    );
}

#[test]
fn a_scheme_with_every_allowed_character_is_external() {
    let text = "[a](a+b.c-d1:x) [b](HTTPS://x) [c](a:) [d](vscode://file/x) [r](real.md)";

    assert_eq!(targets(text), ["real.md"]);
}

#[test]
fn an_autolink_and_a_bare_code_span_are_not_links() {
    let text = "<https://example.org/gone.md> and `gone.md` and `docs/gone.md` and [r](real.md)";

    assert_eq!(targets(text), ["real.md"]);
}

#[test]
fn an_image_is_a_link_to_the_file_it_embeds() {
    assert_eq!(links("![alt](img/gone.png)", &[])[0].target, "img/gone.png");
}

#[test]
fn a_link_in_angle_brackets_and_with_a_title_is_read_by_its_target() {
    let text = "[a](<my file.md>) [b](b.md \"The title\")";

    assert_eq!(targets(text), ["my file.md", "b.md"]);
}

#[test]
fn a_target_padded_with_whitespace_is_read_by_its_target() {
    assert_eq!(
        targets("[a]( gone.md ) [b](\tb.md\t\"t\" ) [c]( <my file.md> )"),
        ["gone.md", "b.md", "my file.md"]
    );
    assert_eq!(problems(&[("a.md", "[a]( gone.md )")])[0].2, "gone.md");
}

#[test]
fn a_parenthesised_title_is_not_part_of_the_target() {
    assert_eq!(
        targets("[a](gone.md (The title)) and [b](b.md 'T') and [c](c.md \"T\")"),
        ["gone.md", "b.md", "c.md"]
    );
    assert_eq!(
        targets("[a](gone.md (unclosed title) [r](real.md)"),
        ["real.md"]
    );
}

#[test]
fn a_reference_definition_is_deliberately_not_a_link() {
    assert_eq!(
        targets("[x][a]\n\n[a]: gone.md \"t\"\n[r](real.md)"),
        ["real.md"]
    );
}

#[test]
fn raw_html_is_deliberately_not_a_link() {
    let text = "<a href=\"gone.md\">x</a> <img src=\"gone.png\" alt=\"y\"> [r](real.md)";

    assert_eq!(targets(text), ["real.md"]);
}

#[test]
fn a_target_broken_across_two_lines_is_deliberately_not_a_link() {
    assert_eq!(
        targets("[a](gone\n.md) and [b](\ngone.md) [r](real.md)"),
        ["real.md"]
    );
}

#[test]
fn parentheses_inside_a_target_are_balanced() {
    assert_eq!(targets("[a](dir/a_(1).md) after"), ["dir/a_(1).md"]);
}

#[test]
fn several_links_on_a_line_are_all_read_in_order() {
    assert_eq!(
        targets("[a](a.md), [b](b.md#x) and [c](#y)"),
        ["a.md", "b.md#x", "#y"]
    );
}

#[test]
fn a_bracket_pair_that_is_not_followed_by_a_target_is_not_a_link() {
    assert_eq!(
        targets("[a] (b.md) and [c]() and [d](unclosed and [e](real.md)"),
        ["real.md"]
    );
}

#[test]
fn a_link_inside_a_fenced_code_block_is_not_counted() {
    let text = "```md\n[a](gone.md)\n```\n\n~~~\n[b](gone.md)\n~~~\n\n[c](real.md)";

    assert_eq!(
        links(text, &[]),
        [Link {
            line: 9,
            target: "real.md".to_owned()
        }]
    );
}

#[test]
fn a_fence_closes_only_with_its_own_character_and_at_least_its_length() {
    let text = "````\n```\n[a](gone.md)\n~~~~\n[b](gone.md)\n````\n[c](real.md)";

    assert_eq!(targets(text), ["real.md"]);
}

#[test]
fn a_line_that_starts_with_an_inline_code_span_opens_no_fence() {
    let text = "`code` starts a line\n[a](gone.md)\n``two`` too\n[b](gone.md)";

    assert_eq!(targets(text), ["gone.md", "gone.md"]);
}

#[test]
fn a_run_of_three_is_the_shortest_fence_and_a_run_of_two_is_not() {
    assert_eq!(targets("``\n[a](gone.md)\n``"), ["gone.md"]);
    assert_eq!(targets("```\n[a](gone.md)\n```\n[r](real.md)"), ["real.md"]);
    assert_eq!(targets("~~\n[a](gone.md)\n~~"), ["gone.md"]);
}

#[test]
fn a_backtick_run_with_a_backtick_in_its_info_string_is_inline_code_and_opens_no_fence() {
    assert_eq!(targets("```x```\n[a](gone.md)"), ["gone.md"]);
    assert_eq!(targets("```x`y\n[a](gone.md)"), ["gone.md"]);
}

#[test]
fn a_tilde_fence_may_have_a_backtick_in_its_info_string() {
    assert_eq!(
        targets("~~~ a`b\n[a](gone.md)\n~~~\n[r](real.md)"),
        ["real.md"]
    );
}

#[test]
fn a_backtick_fence_with_an_info_string_opens_and_a_line_with_one_inside_does_not_close() {
    let text = "```rust\n```rust\n[a](gone.md)\n```\n[b](real.md)";

    assert_eq!(targets(text), ["real.md"]);
}

#[test]
fn a_fence_closes_on_a_run_followed_only_by_spaces() {
    assert_eq!(
        targets("```\n[a](gone.md)\n```   \n[b](real.md)"),
        ["real.md"]
    );
}

#[test]
fn a_fence_indented_three_spaces_is_a_fence_and_one_indented_four_is_code() {
    assert_eq!(
        targets("   ```\n[a](gone.md)\n   ```\n[r](real.md)"),
        ["real.md"]
    );
    assert_eq!(targets("    ```\n[a](gone.md)"), ["gone.md"]);
    assert_eq!(
        targets("```\n[a](gone.md)\n    ```\n[b](gone.md)\n```\n[r](real.md)"),
        ["real.md"],
        "an indented run of four does not close the fence"
    );
}

#[test]
fn a_heading_indented_four_spaces_is_code_and_not_a_heading() {
    assert_eq!(headings("    # Not\n   # Is"), ["is"]);
}

#[test]
fn the_text_after_an_unclosed_fence_is_code() {
    assert_eq!(targets("[r](real.md)\n```\n[a](gone.md)"), ["real.md"]);
}

const TEMPLATE_STATUS: &str =
    "- Status: Accepted | Superseded by [NNNN](NNNN-title.md) | Amended by [NNNN](NNNN-title.md)";

#[test]
fn the_adr_template_placeholder_is_not_counted_in_either_occurrence() {
    let found = check(
        &docs(&[("docs/adr/template.md", TEMPLATE_STATUS)]),
        &no_entries(),
    );

    assert_eq!((found.links, found.violations), (0, vec![]));
}

#[test]
fn a_placeholder_is_exempt_only_in_the_adr_template_and_only_in_its_exact_form() {
    let text = "[a](NNNN-title.md#x) [b](docs/NNNN-title.md) [c](NNNN-title.md.bak) [d](...) [e](nnnn-title.md)";

    let found = check(&docs(&[("docs/adr/template.md", text)]), &no_entries());

    assert_eq!(found.links, 5);
    assert_eq!(found.violations.len(), 5);
}

#[test]
fn a_placeholder_is_reported_in_every_file_but_the_adr_template() {
    for file in ["docs/other.md", "docs/adr/README.md", "docs/adr/0001-x.md"] {
        let found = problems(&[(file, "[a](NNNN-title.md) [b](…)")]);

        let targets: Vec<_> = found.iter().map(|f| f.2.as_str()).collect();
        assert_eq!(targets, ["NNNN-title.md", "…"], "in {file}");
    }
}

#[test]
fn an_adr_that_leaves_a_link_unfilled_is_reported() {
    let found = problems(&[("docs/adr/0123-x.md", "- Status: Accepted. Amends [0122](…)")]);

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].2, "…");
}

#[test]
fn a_link_inside_an_inline_code_span_is_not_a_link() {
    let text = "`[a](gone.md)` and ``[b](gone.md) with ` inside`` and [c](real.md)";

    let found = check(&docs(&[("a.md", text), ("real.md", "")]), &no_entries());

    assert_eq!((found.links, found.violations), (1, vec![]));
}

#[test]
fn a_backtick_that_closes_no_span_leaves_the_text_after_it_as_prose() {
    let found = problems(&[("a.md", "a ` b [c](gone.md) and ``x [d](gone.md)")]);

    let targets: Vec<_> = found.iter().map(|f| f.2.as_str()).collect();
    assert_eq!(targets, ["gone.md", "gone.md"]);
}

#[test]
fn a_link_after_an_inline_code_span_is_still_read() {
    let found = problems(&[("a.md", "`x` [c](gone.md) `y`")]);

    assert_eq!(found.len(), 1);
}

#[test]
fn the_text_of_a_link_may_hold_a_code_span() {
    let found = problems(&[("a.md", "[`x`](gone.md)")]);

    assert_eq!(found.len(), 1);
}

#[test]
fn a_heading_slug_is_lowercase_with_spaces_as_hyphens() {
    assert_eq!(slug("Second Part"), "second-part");
}

#[test]
fn a_heading_slug_drops_punctuation_and_keeps_hyphens_underscores_and_digits() {
    assert_eq!(
        slug("M10i: A broken link, e.g. `x_y`-z (v2.0)?"),
        "m10i-a-broken-link-eg-x_y-z-v20"
    );
}

#[test]
fn a_heading_slug_keeps_every_space_so_a_dropped_character_leaves_a_double_hyphen() {
    assert_eq!(slug("Rules & Duties"), "rules--duties");
}

#[test]
fn a_heading_slug_reads_a_link_as_its_text_and_ignores_emphasis() {
    assert_eq!(
        slug("The [spec](a.md) is **normative**"),
        "the-spec-is-normative"
    );
}

#[test]
fn a_heading_slug_reads_underscore_emphasis_as_its_text() {
    assert_eq!(slug("The _keep_ rule"), "the-keep-rule");
    assert_eq!(slug("_first_ and _second_"), "first-and-second");
}

#[test]
fn a_heading_slug_keeps_an_underscore_that_is_not_emphasis() {
    assert_eq!(slug("snake_case_name and a_b"), "snake_case_name-and-a_b");
    assert_eq!(slug("a lone _ and _open"), "a-lone-_-and-_open");
    assert_eq!(slug("`_kept_` literal"), "_kept_-literal");
}

#[test]
fn a_heading_slug_drops_html_tags_and_keeps_a_less_than_sign_that_opens_none() {
    assert_eq!(slug("v<version> of <b>it</b>"), "v-of-it");
    assert_eq!(slug("a < b"), "a--b");
}

#[test]
fn a_link_to_a_heading_with_underscore_emphasis_resolves_by_the_text_and_not_the_underscores() {
    let files = |anchor: &str| {
        [
            ("a.md".to_owned(), format!("[b](b.md#{anchor})")),
            ("b.md".to_owned(), "## The _keep_ rule".to_owned()),
        ]
    };
    let run = |anchor: &str| {
        let owned = files(anchor);
        let refs: Vec<(&str, &str)> = owned
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        problems(&refs)
    };

    assert_eq!(run("the-keep-rule"), []);
    assert_eq!(run("the-_keep_-rule")[0].3, Problem::MissingAnchor);
}

#[test]
fn a_heading_that_equals_a_suffixed_anchor_makes_the_next_repeat_move_past_it() {
    assert_eq!(
        headings("## Notes\n\n## Notes-1\n\n## Notes\n\n## Notes"),
        ["notes", "notes-1", "notes-2", "notes-3"]
    );
}

#[test]
fn a_heading_slug_keeps_letters_of_any_script() {
    assert_eq!(slug("Über Größe"), "über-größe");
}

#[test]
fn headings_are_the_atx_lines_outside_fences_with_a_closing_run_of_hashes_dropped() {
    let text = "# One\n\n## Two ##\n\n```\n# not a heading\n```\n\n####### seven\n\n#nospace\n\n   ### Indented";

    assert_eq!(headings(text), ["one", "two", "indented"]);
}

#[test]
fn a_repeated_heading_takes_a_numeric_suffix_from_its_second_occurrence() {
    assert_eq!(
        headings("## Notes\n\n## Notes\n\n## Notes\n\n## Other"),
        ["notes", "notes-1", "notes-2", "other"]
    );
}

#[test]
fn a_link_to_the_second_of_two_equal_headings_resolves() {
    let files = [
        ("a.md", "[b](b.md#notes-1)"),
        ("b.md", "## Notes\n\n## Notes"),
    ];

    assert_eq!(problems(&files), []);
    assert_eq!(
        problems(&[
            ("a.md", "[b](b.md#notes-2)"),
            ("b.md", "## Notes\n\n## Notes")
        ])
        .len(),
        1
    );
}

#[test]
fn a_heading_inside_a_fence_is_not_an_anchor() {
    let files = [("a.md", "[b](b.md#inside)"), ("b.md", "```\n# Inside\n```")];

    assert_eq!(problems(&files)[0].3, Problem::MissingAnchor);
}

#[test]
fn every_violation_of_every_file_is_reported_in_path_and_line_order() {
    let found = problems(&[("b.md", "[x](x.md)"), ("a.md", "[y](y.md)\n[z](z.md)")]);

    let order: Vec<_> = found.iter().map(|f| (f.0.as_str(), f.1)).collect();
    assert_eq!(order, [("a.md", 1), ("a.md", 2), ("b.md", 1)]);
}

#[test]
fn a_clean_report_says_how_much_it_read_and_a_dirty_one_names_each_link_and_the_count() {
    let clean = check(&docs(&[("a.md", "[b](b.md)"), ("b.md", "")]), &no_entries());
    let dirty = check(
        &docs(&[("a.md", "[g](gone.md)\n[h](b.md#nope)"), ("b.md", "# B")]),
        &no_entries(),
    );

    assert_eq!(
        clean.to_string(),
        "2 Markdown files, 1 intra-repository link: every one resolves"
    );
    assert_eq!(
        dirty.to_string(),
        "a.md:1: gone.md: no such file\n\
         a.md:2: b.md#nope: no heading of b.md has the anchor #nope\n\
         2 of 2 intra-repository links do not resolve"
    );
}

#[test]
fn an_escaping_link_is_reported_as_leaving_the_repository() {
    let dirty = check(&docs(&[("a.md", "[g](../gone.md)")]), &no_entries());

    assert!(
        dirty
            .to_string()
            .starts_with("a.md:1: ../gone.md: leaves the repository\n")
    );
}

mod collecting {
    use super::*;

    fn tree(name: &str, files: &[&str]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("xtask-links-{}-{name}", std::process::id()));
        drop(fs::remove_dir_all(&root));
        for file in files {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, format!("# {file}")).unwrap();
        }
        root
    }

    fn found(root: &Path) -> Vec<String> {
        collect(root)
            .unwrap()
            .docs
            .keys()
            .map(|path| path.display().to_string())
            .collect()
    }

    #[test]
    fn every_markdown_file_at_any_depth_is_collected_with_its_text_and_a_relative_path() {
        let root = tree(
            "depth",
            &[
                "README.md",
                "docs/a.md",
                ".opencode/skills/s/SKILL.md",
                "docs/a.txt",
            ],
        );

        assert_eq!(
            found(&root),
            [".opencode/skills/s/SKILL.md", "README.md", "docs/a.md"]
        );
        assert_eq!(
            collect(&root).unwrap().docs[Path::new("docs/a.md")],
            "# docs/a.md"
        );
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn what_git_does_not_track_is_not_collected() {
        let root = tree(
            "untracked",
            &[
                "docs/a.md",
                ".git/x.md",
                "target/x.md",
                "sdks/ts/node_modules/p/README.md",
                "sdks/java/build/x.md",
                "sdks/java/.gradle/x.md",
                "sdks/python/.venv/x.md",
                ".brief/BRIEF.md",
                "dist/x.md",
                "coverage/x.md",
                "capture/x.md",
            ],
        );

        assert_eq!(found(&root), ["docs/a.md"]);
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn a_directory_named_like_a_root_only_ignore_is_collected_below_the_root() {
        let root = tree(
            "root-only",
            &[
                "docs/capture/a.md",
                "sdks/ts/coverage/b.md",
                "docs/target/c.md",
                "sdks/dist/d.md",
                "docs/.brief/e.md",
                "capture/f.md",
            ],
        );

        assert_eq!(
            found(&root),
            [
                "docs/.brief/e.md",
                "docs/capture/a.md",
                "docs/target/c.md",
                "sdks/dist/d.md",
                "sdks/ts/coverage/b.md",
            ]
        );
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn a_directory_ignored_at_any_depth_is_skipped_at_every_depth() {
        let root = tree(
            "any-depth",
            &[
                "docs/a.md",
                "__pycache__/x.md",
                "sdks/python/__pycache__/x.md",
                "a/b/node_modules/x.md",
                "a/b/c/.git/x.md",
            ],
        );

        assert_eq!(found(&root), ["docs/a.md"]);
        drop(fs::remove_dir_all(&root));
    }

    #[cfg(unix)]
    #[test]
    fn a_symbolic_link_is_carried_and_never_followed() {
        let root = tree("symlink", &["docs/a.md", "elsewhere/b.md"]);
        std::os::unix::fs::symlink(root.join("elsewhere"), root.join("docs/dir")).unwrap();
        std::os::unix::fs::symlink(root.join("elsewhere/b.md"), root.join("docs/file.md")).unwrap();
        std::os::unix::fs::symlink(root.join("docs"), root.join("docs/loop")).unwrap();

        let carried = collect(&root).unwrap();

        assert_eq!(
            carried
                .docs
                .keys()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>(),
            ["docs/a.md", "elsewhere/b.md"]
        );
        assert!(carried.entries.contains(Path::new("docs/dir")));
        assert!(carried.entries.contains(Path::new("docs/file.md")));
        assert!(!carried.entries.contains(Path::new("docs/dir/b.md")));
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn every_file_and_directory_the_repository_carries_is_an_entry_and_what_it_ignores_is_not() {
        let root = tree(
            "entries",
            &[
                "crates/x/src/lib.rs",
                "docs/a.md",
                "lcov.info",
                "docs/.DS_Store",
                "target/debug/x.txt",
                "sdks/ts/node_modules/p/i.js",
            ],
        );

        let carried = collect(&root).unwrap();

        let entries: Vec<_> = carried
            .entries
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        assert_eq!(
            entries,
            [
                "crates",
                "crates/x",
                "crates/x/src",
                "crates/x/src/lib.rs",
                "docs",
                "docs/a.md",
                "sdks",
                "sdks/ts",
            ]
        );
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn a_root_that_cannot_be_read_is_an_error_and_not_an_empty_repository() {
        let root = std::env::temp_dir().join(format!("xtask-links-{}-absent", std::process::id()));

        assert!(collect(&root).is_err());
    }
}
