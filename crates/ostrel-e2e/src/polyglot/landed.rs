//! What this repository shows of a port's matrix fixtures: the sources it committed, the recipe that builds
//! them and the executables a gate left behind. A language the register records as a gap is one the
//! repository shows none of these for, and each of them is read from the repository rather than from a tree a
//! gate of one language happens to have written on this machine.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::polyglot::fixtures::{canonical_fixture_path, fixture_tree_path, sdk_tree_path};
use crate::polyglot::language::{Language, Role};

/// The recipe that builds the matrix fixtures of every ported SDK.
pub const FIXTURES_RECIPE: &str = "polyglot-fixtures";

/// The recipe that gates the SDK of `language`, which a landed port is checked by.
pub fn gate_recipe(language: Language) -> String {
    format!("ready-{}", language.slug())
}

/// The file that holds the recipes of this repository.
const RECIPES: &str = "justfile";

/// The list of what a fixture tree does not commit, which lives in the tree.
const IGNORE_LIST: &str = ".gitignore";

/// What the repository shows of the matrix fixtures of one language.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Signs {
    /// The fixture sources the port committed, which only a port that wrote fixtures has.
    pub sources: Vec<PathBuf>,
    /// Whether the recipe that builds the matrix fixtures builds this language's.
    pub recipe_builds: bool,
    /// The fixture executables a gate built on this machine.
    pub executables: Vec<PathBuf>,
}

impl Signs {
    /// Every sign that this port is in the matrix, each said in a sentence of its own. A language the
    /// register records as a gap has none of them; anything here names what the row must be deleted for.
    pub fn of_a_port_in_the_matrix(&self) -> Vec<String> {
        let mut signs: Vec<String> = self
            .sources
            .iter()
            .map(|source| format!("{} is a committed fixture source", source.display()))
            .collect();
        if self.recipe_builds {
            signs.push(format!("`just {FIXTURES_RECIPE}` builds its fixtures"));
        }
        signs.extend(
            self.executables
                .iter()
                .map(|built| format!("{} is a built fixture", built.display())),
        );
        signs
    }
}

/// Whether the SDK of `language` has landed in the repository under `root`: its tree is committed and the
/// recipes hold the gate that checks it. The gate is what tells a landed port from a directory that happens
/// to be there, and neither reading needs anything built on this machine.
pub fn sdk_landed(root: &Path, language: Language) -> io::Result<bool> {
    let recipes = fs::read_to_string(root.join(RECIPES))?;
    Ok(sdk_tree_path(root, language).is_dir() && defines(&recipes, &gate_recipe(language)))
}

/// What the repository under `root` shows of the matrix fixtures of `language`.
pub fn signs_of(root: &Path, language: Language) -> io::Result<Signs> {
    let recipes = fs::read_to_string(root.join(RECIPES))?;
    let executables = Role::ALL
        .into_iter()
        .map(|role| canonical_fixture_path(root, language, role))
        .filter(|built| built.is_file())
        .collect();
    Ok(Signs {
        sources: committed_sources(root, language)?,
        recipe_builds: recipe_builds(&recipes, language),
        executables,
    })
}

/// The files of the fixture tree of `language` that the port committed: everything under the tree that its
/// own ignore list does not hide, the ignore list itself apart.
fn committed_sources(root: &Path, language: Language) -> io::Result<Vec<PathBuf>> {
    let tree = fixture_tree_path(root, language);
    if !tree.is_dir() {
        return Ok(Vec::new());
    }
    let mut ignored = Ignored::of(&ignore_list(&tree)?);
    for ancestor in tree
        .ancestors()
        .skip(1)
        .take_while(|above| above.starts_with(root))
    {
        ignored = ignored.under(&ignore_list(ancestor)?);
    }
    let mut found = Vec::new();
    files_under(&tree, Path::new(""), &ignored, &mut found)?;
    found.sort();
    Ok(found)
}

/// Every file under `directory`, which is `within` the fixture tree, that `ignored` does not hide.
fn files_under(
    directory: &Path,
    within: &Path,
    ignored: &Ignored,
    found: &mut Vec<PathBuf>,
) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let relative = within.join(entry.file_name());
        if ignored.hides(&relative)
            || (within.as_os_str().is_empty() && entry.file_name() == IGNORE_LIST)
        {
            continue;
        }
        if entry.file_type()?.is_dir() {
            files_under(&entry.path(), &relative, ignored, found)?;
        } else {
            found.push(entry.path());
        }
    }
    Ok(())
}

/// Whether the recipe that builds the matrix fixtures builds those of `language`: by a line of its own body that
/// runs something of the language's tree, or by depending on a recipe of the language, `<recipe>-<slug>`, whose
/// body does.
fn recipe_builds(recipes: &str, language: Language) -> bool {
    let own = format!("{FIXTURES_RECIPE}-{}", language.slug());
    let depends = recipes
        .lines()
        .find(|line| is_the_recipe(line, FIXTURES_RECIPE))
        .and_then(|line| line.split_once(':'))
        .is_some_and(|(_, dependencies)| dependencies.split_whitespace().any(|name| name == own));
    runs_tree_of(recipes, FIXTURES_RECIPE, language)
        || (depends && runs_tree_of(recipes, &own, language))
}

/// Whether a line of the body of the recipe `name` runs something under the tree of `language`.
fn runs_tree_of(recipes: &str, name: &str, language: Language) -> bool {
    let tree = format!("sdks/{}/", language.slug());
    recipes
        .lines()
        .skip_while(|line| !is_the_recipe(line, name))
        .skip(1)
        .take_while(|line| line.trim().is_empty() || line.starts_with(char::is_whitespace))
        .any(|line| line.contains(&tree))
}

/// Whether `recipes` defines the recipe called `name`.
fn defines(recipes: &str, name: &str) -> bool {
    recipes.lines().any(|line| is_the_recipe(line, name))
}

/// Whether `line` opens the recipe called `name`, which a line that merely runs it is not.
fn is_the_recipe(line: &str, name: &str) -> bool {
    line.strip_prefix(name)
        .is_some_and(|rest| rest.starts_with(':') || rest.starts_with(' '))
}

/// What a fixture tree does not commit. Only plain names are understood; a pattern that is no plain name
/// hides nothing, so a file it meant to hide counts as a source and fails the check, never the other way
/// round.
#[derive(Default)]
struct Ignored {
    /// Names that hide only what lies directly in the fixture tree.
    anchored: Vec<String>,
    /// Names that hide a file wherever under the tree it lies.
    anywhere: Vec<String>,
}

impl Ignored {
    /// The list the fixture tree keeps of its own: a name with a leading `/` hides only what lies directly
    /// in the tree, and any other name hides a file of that name wherever it lies.
    fn of(list: &str) -> Self {
        let mut ignored = Self::default();
        for (anchored, name) in names(list) {
            if anchored {
                ignored.anchored.push(name);
            } else {
                ignored.anywhere.push(name);
            }
        }
        ignored
    }

    /// The list of a directory the fixture tree lies under. A name anchored there names a file of that
    /// directory and hides nothing here.
    fn under(mut self, list: &str) -> Self {
        self.anywhere
            .extend(names(list).filter_map(|(anchored, name)| (!anchored).then_some(name)));
        self
    }

    /// Whether the file at `relative`, under the fixture tree, is hidden by this list.
    fn hides(&self, relative: &Path) -> bool {
        let mut components = relative
            .components()
            .filter_map(|component| component.as_os_str().to_str());
        let Some(first) = components.next() else {
            return false;
        };
        self.anchored.iter().any(|name| name == first)
            || std::iter::once(first)
                .chain(components)
                .any(|component| self.anywhere.iter().any(|name| name == component))
    }
}

/// Every plain name of an ignore list, and whether it is anchored to the directory of the list.
fn names(list: &str) -> impl Iterator<Item = (bool, String)> {
    list.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            (
                line.starts_with('/'),
                line.trim_start_matches('/')
                    .trim_end_matches('/')
                    .to_owned(),
            )
        })
        .filter(|(_anchored, name)| !name.is_empty() && !name.contains(['*', '?', '[', '!', '/']))
}

/// The ignore list a directory keeps, or nothing where it keeps none.
fn ignore_list(directory: &Path) -> io::Result<String> {
    match fs::read_to_string(directory.join(IGNORE_LIST)) {
        Ok(list) => Ok(list),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
#[path = "landed_test.rs"]
mod landed_test;
