use super::*;

const RECIPE: &str = "\
# The fixtures every ported SDK plays the cross-language matrix with.
polyglot-fixtures:
    sdks/python/scripts/build-fixtures.sh

e2e *args:
    cargo nextest run --package ostrel-e2e sdks/ts/scripts/build-fixtures.sh
";

fn signs(sources: &[&str], recipe: bool, executables: &[&str]) -> Signs {
    Signs {
        sources: sources.iter().map(PathBuf::from).collect(),
        recipe_builds: recipe,
        executables: executables.iter().map(PathBuf::from).collect(),
    }
}

#[test]
fn a_language_the_repository_shows_nothing_of_is_a_port_that_has_not_landed() {
    assert_eq!(
        signs(&[], false, &[]).of_a_port_in_the_matrix(),
        Vec::<String>::new()
    );
}

#[test]
fn a_committed_fixture_source_is_a_sign_the_port_landed_and_names_the_file() {
    let found = signs(&["/repo/sdks/ts/fixtures/caller.ts"], false, &[]).of_a_port_in_the_matrix();

    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found
            .first()
            .is_some_and(|sign| sign.contains("/repo/sdks/ts/fixtures/caller.ts")),
        "{found:?}"
    );
}

#[test]
fn a_recipe_that_builds_the_fixtures_is_a_sign_the_port_landed() {
    let found = signs(&[], true, &[]).of_a_port_in_the_matrix();

    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found
            .first()
            .is_some_and(|sign| sign.contains(FIXTURES_RECIPE)),
        "{found:?}"
    );
}

#[test]
fn a_built_fixture_executable_is_a_sign_the_port_landed_and_names_it() {
    let found =
        signs(&[], false, &["/repo/sdks/java/fixtures/responder"]).of_a_port_in_the_matrix();

    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found
            .first()
            .is_some_and(|sign| sign.contains("/repo/sdks/java/fixtures/responder")),
        "{found:?}"
    );
}

#[test]
fn every_sign_is_reported_and_not_only_the_first() {
    assert_eq!(
        signs(&["/a", "/b"], true, &["/c"])
            .of_a_port_in_the_matrix()
            .len(),
        4
    );
}

#[test]
fn the_recipe_builds_the_fixtures_of_the_language_whose_tree_one_of_its_lines_names() {
    assert!(recipe_builds(RECIPE, Language::Python));
}

#[test]
fn a_language_the_recipe_names_no_line_of_is_not_built_by_it() {
    assert!(!recipe_builds(RECIPE, Language::Java));
}

/// A line of another recipe is not the fixtures recipe's, so a port whose build script is run elsewhere is
/// still read as unbuilt here.
#[test]
fn a_line_of_another_recipe_is_not_the_fixtures_recipe() {
    assert!(!recipe_builds(RECIPE, Language::TypeScript));
}

#[test]
fn a_justfile_without_the_fixtures_recipe_builds_nothing() {
    assert!(!recipe_builds(
        "e2e:\n    cargo nextest run\n",
        Language::Python
    ));
}

#[test]
fn the_gate_of_a_port_is_the_recipe_that_checks_its_language() {
    assert_eq!(gate_recipe(Language::Java), "ready-java");
    assert_eq!(gate_recipe(Language::TypeScript), "ready-ts");
    assert_eq!(gate_recipe(Language::Python), "ready-python");
}

#[test]
fn a_recipe_the_recipes_open_is_defined() {
    assert!(defines(RECIPE, FIXTURES_RECIPE));
    assert!(defines(RECIPE, "e2e"));
}

#[test]
fn a_recipe_no_line_of_the_recipes_opens_is_not_defined() {
    assert!(!defines(RECIPE, "ready-java"));
}

/// A recipe another one runs is no recipe of its own, so a gate named in the body of one is not read as
/// defined.
#[test]
fn a_recipe_named_in_the_body_of_another_is_not_defined() {
    assert!(!defines("ready:\n    just ready-java\n", "ready-java"));
}

/// A longer name that begins with the one asked for is another recipe.
#[test]
fn a_recipe_whose_name_begins_with_the_one_asked_for_is_another_recipe() {
    assert!(!defines("ready-java-licences:\n    true\n", "ready-java"));
}

#[test]
fn a_file_the_ignore_list_of_the_fixture_tree_hides_is_no_committed_source() {
    let ignored = Ignored::of("/generated/\n/caller\n/responder\n");

    assert!(ignored.hides(Path::new("caller")));
    assert!(ignored.hides(Path::new("responder")));
    assert!(ignored.hides(Path::new("generated/matrix_pb2.py")));
}

#[test]
fn a_file_the_ignore_list_does_not_name_is_a_committed_source() {
    let ignored = Ignored::of("/generated/\n/caller\n/responder\n");

    assert!(!ignored.hides(Path::new("matrix/caller.py")));
    assert!(!ignored.hides(Path::new("matrix/responder.py")));
}

#[test]
fn comments_and_blank_lines_of_an_ignore_list_hide_nothing() {
    let ignored = Ignored::of("# the launchers the gate writes\n\n/caller\n");

    assert!(!ignored.hides(Path::new("the")));
    assert!(!ignored.hides(Path::new("")));
    assert!(ignored.hides(Path::new("caller")));
}

/// Only plain names are understood, and a pattern that is not one hides nothing: an unread pattern makes a
/// built file count as a source, which fails the check, and never the other way round.
#[test]
fn a_pattern_that_is_no_plain_name_hides_nothing() {
    let ignored = Ignored::of("*.pyc\n");

    assert!(!ignored.hides(Path::new("matrix/caller.pyc")));
}

/// What a directory above the fixture tree hides is hidden under the tree too, wherever it lies: the caches
/// of a language are kept out of its sources by the ignore list of the repository, not by a list of its own.
#[test]
fn a_name_an_ignore_list_above_the_tree_hides_is_hidden_under_the_tree_at_any_depth() {
    let ignored = Ignored::of("/caller\n").under("__pycache__/\n");

    assert!(ignored.hides(Path::new("matrix/__pycache__/caller.cpython-311.pyc")));
    assert!(ignored.hides(Path::new("__pycache__/caller.cpython-311.pyc")));
    assert!(!ignored.hides(Path::new("matrix/caller.py")));
}

/// A name anchored in a list above the tree names a file of that directory, and the file of that name under
/// the tree is the port's own.
#[test]
fn a_name_anchored_above_the_tree_hides_nothing_under_it() {
    assert!(
        !Ignored::of("")
            .under("/target\n")
            .hides(Path::new("target"))
    );
}

/// A name the tree's own list anchors hides what lies directly in the tree, and a file of that name in a
/// subdirectory is a source.
#[test]
fn a_name_the_tree_anchors_hides_only_what_lies_directly_in_it() {
    let ignored = Ignored::of("/caller\n");

    assert!(ignored.hides(Path::new("caller")));
    assert!(!ignored.hides(Path::new("matrix/caller")));
}

#[test]
fn a_tree_with_no_ignore_list_hides_nothing() {
    assert!(!Ignored::of("").hides(Path::new("caller")));
}

const SPLIT_RECIPE: &str = "\
polyglot-fixtures: polyglot-fixtures-python polyglot-fixtures-java

polyglot-fixtures-python:
    sdks/python/scripts/build-fixtures.sh

polyglot-fixtures-java:
    sdks/java/scripts/build-fixtures.sh

polyglot-fixtures-ts:
    sdks/ts/scripts/build-fixtures.sh
";

/// A recipe may be made of one recipe per language, which the fixtures recipe depends on.
#[test]
fn the_recipe_builds_the_fixtures_of_every_language_it_depends_on_a_recipe_for() {
    assert!(recipe_builds(SPLIT_RECIPE, Language::Python));
    assert!(recipe_builds(SPLIT_RECIPE, Language::Java));
}

/// A per-language recipe that the fixtures recipe does not depend on builds nothing for it.
#[test]
fn a_recipe_of_a_language_the_fixtures_recipe_does_not_depend_on_is_not_built_by_it() {
    assert!(!recipe_builds(SPLIT_RECIPE, Language::TypeScript));
}
