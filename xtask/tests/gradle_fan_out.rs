//! How many Gradle builds one pull-request event starts, counted from the workflows themselves.
//!
//! The builds resolve the same artefacts from the same repositories at once, and a repository that answers one of
//! them with a refusal fails a job for a reason outside the build. A mirror of those repositories is the fix that
//! removes the cause and lies outside this repository; what this repository can hold is the fan-out, so that a job
//! added to a workflow is a decision and not an accident. `needs:` cannot order jobs of different workflows, so
//! every file of `.github/workflows` is read.
//!
//! A job starts a Gradle build when a step of it runs Gradle, which is read from what the step runs and not from
//! the setup it has: a step that is `./gradlew`, or a `just` recipe or a shell script that reaches it. The runners'
//! own images ship a JDK, so a job with no `setup-java` runs Gradle all the same, and counting the setup would count
//! it as no build. Each cell of the job's matrix, after `include` and `exclude`, is a build, unless the step is held
//! to some cells by a condition on the matrix. Nothing here reads a clock, a port or the network.
//!
//! What this count does not read, which fails loudly where it is met and is otherwise a limit:
//! - a matrix or a condition it cannot evaluate (an expression such as `fromJSON(...)`, a condition on anything but
//!   `matrix.<key> == '<value>'` and `!=`, joined by `&&` and `||`), and a job that calls a reusable workflow or a
//!   local action: each is reported as a failure of the count and never counted as none;
//! - Gradle reached through something other than a shell script or a `just` recipe (a Python or Node script, a
//!   Make target, a container image), and a script named `*-test.sh`, which stands a Gradle in for the real one;
//! - a job that only runs after a tag-only job it `needs`, or whose condition names a tag without an event: it is
//!   counted, which fails loudly as a count that is too high.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

type Failure = Box<dyn Error>;

const JDK_SETUP: &str = "actions/setup-java@";
const GRADLE_SETUP: &str = "gradle/actions/setup-gradle@";
const CACHE_ACTION: &str = "actions/cache@";

/// The builds one pull-request event starts, by job, and the reason each is allowed. A job added to a workflow
/// that runs Gradle fails the test below until it is listed here, which is the moment to ask whether it must be a
/// separate build.
const BUILDS: [(&str, usize); 6] = [
    ("ci/consumers-java", 1),
    ("ci/example-tests-java", 1),
    ("ci/java-fixtures", 1),
    ("ci/ready-java", 1),
    ("ci/sdk-conformance", 1),
    ("release/package-maven", 1),
];

type Builds = BTreeMap<String, usize>;
type Cell = BTreeMap<String, String>;

fn root() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/.."))
}

fn parse(yaml: &str) -> Result<Value, Failure> {
    Ok(serde_saphyr::from_str(yaml)?)
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn scalar(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), ToOwned::to_owned)
}

fn steps(job: &Value) -> Vec<&Value> {
    job.get("steps")
        .and_then(Value::as_array)
        .map_or_default(|steps| steps.iter().collect())
}

fn jobs(workflow: &Value) -> Vec<(&String, &Value)> {
    workflow
        .get("jobs")
        .and_then(Value::as_object)
        .map_or_default(|jobs| jobs.iter().collect())
}

/// Every workflow file of `directory`, by file stem, in the order of their names.
fn workflow_files(directory: &Path) -> Result<Vec<(String, String)>, Failure> {
    let mut files = Vec::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        let is_workflow = path
            .extension()
            .is_some_and(|extension| extension == "yml" || extension == "yaml");
        if let (true, Some(stem)) = (is_workflow, path.file_stem()) {
            files.push((
                stem.to_string_lossy().into_owned(),
                fs::read_to_string(&path)?,
            ));
        }
    }
    files.sort();
    Ok(files)
}

fn workflow(file: &str) -> Result<String, Failure> {
    Ok(fs::read_to_string(
        root().join(".github/workflows").join(file),
    )?)
}

/// Whether the workflow starts on a pull request at all, however `on:` is written: a mapping of events, a list of
/// them, or one.
fn runs_on_pull_requests(workflow: &Value) -> bool {
    let is_pull_request = |event: &str| matches!(event, "pull_request" | "pull_request_target");
    match workflow.get("on") {
        Some(Value::Object(events)) => events.keys().any(|event| is_pull_request(event)),
        Some(Value::Array(events)) => events
            .iter()
            .any(|event| event.as_str().is_some_and(is_pull_request)),
        Some(Value::String(event)) => is_pull_request(event),
        _ => false,
    }
}

/// A job with no condition starts on every event; one with a condition starts on a pull request only when the
/// condition does not name another event.
fn starts_on_a_pull_request(job: &Value) -> bool {
    let condition = text(job, "if");
    condition.is_empty()
        || !condition.contains("github.event_name")
        || condition.contains("pull_request")
}

/// The cells of the job's matrix: the product of its axes, less what `exclude` names, plus what `include` adds,
/// where an entry of `include` that agrees with a cell on every axis it names extends that cell and adds none.
fn cells_of(id: &str, job: &Value) -> Result<Vec<Cell>, Failure> {
    let Some(matrix) = job
        .get("strategy")
        .and_then(|strategy| strategy.get("matrix"))
    else {
        return Ok(vec![Cell::new()]);
    };
    let Some(matrix) = matrix.as_object() else {
        return Err(format!(
            "the matrix of `{id}` is an expression, {}: its cells cannot be counted",
            scalar(matrix)
        )
        .into());
    };
    let mut axes: Vec<(&String, Vec<String>)> = Vec::new();
    for (key, values) in matrix.iter().filter(|(key, _)| !is_modifier(key)) {
        let Some(values) = values.as_array() else {
            return Err(format!(
                "the axis `{key}` of the matrix of `{id}` is an expression, {}: its cells cannot be counted",
                scalar(values)
            )
            .into());
        };
        axes.push((key, values.iter().map(scalar).collect()));
    }
    let mut cells: Vec<Cell> = Vec::new();
    for (index, (key, values)) in axes.iter().enumerate() {
        let before = if index == 0 { vec![Cell::new()] } else { cells };
        cells = before
            .iter()
            .flat_map(|cell| {
                values.iter().map(|value| {
                    let mut wider = cell.clone();
                    wider.insert((*key).clone(), value.clone());
                    wider
                })
            })
            .collect();
    }
    for excluded in entries(matrix.get("exclude")) {
        cells.retain(|cell| !agrees(cell, &excluded, |_| true));
    }
    let axis_keys: BTreeSet<&String> = axes.iter().map(|(key, _)| *key).collect();
    let original = cells.len();
    for included in entries(matrix.get("include")) {
        let mut extended = false;
        for cell in cells.iter_mut().take(original) {
            if agrees(cell, &included, |key| axis_keys.contains(key)) {
                extended = true;
                for (key, value) in &included {
                    cell.entry(key.clone()).or_insert_with(|| value.clone());
                }
            }
        }
        if !extended {
            cells.push(included);
        }
    }
    if cells.is_empty() && axes.is_empty() && matrix.get("include").is_none() {
        cells.push(Cell::new());
    }
    Ok(cells)
}

fn is_modifier(key: &str) -> bool {
    matches!(key, "include" | "exclude")
}

fn entries(list: Option<&Value>) -> Vec<Cell> {
    list.and_then(Value::as_array).map_or_default(|list| {
        list.iter()
            .filter_map(Value::as_object)
            .map(|entry| {
                entry
                    .iter()
                    .map(|(key, value)| (key.clone(), scalar(value)))
                    .collect()
            })
            .collect()
    })
}

/// Whether `entry` and `cell` hold the same value for every key of `entry` that `relevant` accepts.
fn agrees(cell: &Cell, entry: &Cell, relevant: impl Fn(&String) -> bool) -> bool {
    entry
        .iter()
        .filter(|(key, _)| relevant(key))
        .all(|(key, value)| cell.get(key) == Some(value))
}

/// Whether `condition` holds in `cell`: a condition on the matrix, `matrix.<key> == '<value>'` or `!=`, joined by
/// `&&` and `||`. Anything else is a failure of the count, which never takes a condition it cannot read as true or
/// as false.
fn holds(condition: &str, cell: &Cell) -> Result<bool, Failure> {
    let condition = condition.trim();
    let condition = condition
        .strip_prefix("${{")
        .and_then(|inner| inner.strip_suffix("}}"))
        .map_or(condition, str::trim);
    if condition.is_empty() {
        return Ok(true);
    }
    for alternative in condition.split("||") {
        let mut all = true;
        for atom in alternative.split("&&") {
            all &= atom_holds(atom.trim(), cell)?;
        }
        if all {
            return Ok(true);
        }
    }
    Ok(false)
}

fn atom_holds(atom: &str, cell: &Cell) -> Result<bool, Failure> {
    let (left, wanted, equal) = atom
        .split_once(" == ")
        .map(|(left, wanted)| (left, wanted, true))
        .or_else(|| {
            atom.split_once(" != ")
                .map(|(left, wanted)| (left, wanted, false))
        })
        .ok_or_else(|| format!("the condition `{atom}` is not one this count reads"))?;
    let key = left.trim().strip_prefix("matrix.").ok_or_else(|| {
        format!("the condition `{atom}` is not on the matrix: this count cannot read it")
    })?;
    let wanted = wanted.trim().trim_matches('\'');
    Ok((cell.get(key).map(String::as_str) == Some(wanted)) == equal)
}

/// What `run`, with the matrix of `cell` put in, reaches: whether it ends up running Gradle.
struct Reach {
    root: PathBuf,
    recipes: BTreeMap<String, Recipe>,
}

struct Recipe {
    parameters: Vec<String>,
    dependencies: Vec<Vec<String>>,
    body: Vec<String>,
}

impl Reach {
    fn of_the_repository() -> Result<Self, Failure> {
        let root = root();
        let justfile = fs::read_to_string(root.join("justfile"))?;
        Ok(Self {
            recipes: recipes_of(&justfile),
            root,
        })
    }

    fn run_reaches_gradle(&self, run: &str, cell: &Cell) -> bool {
        let mut visited = BTreeSet::new();
        run.lines()
            .any(|line| self.line_reaches_gradle(&put_in(line, cell), &self.root, &mut visited))
    }

    fn line_reaches_gradle(
        &self,
        line: &str,
        directory: &Path,
        visited: &mut BTreeSet<String>,
    ) -> bool {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            return false;
        }
        let words: Vec<&str> = line
            .split(|character: char| character.is_whitespace() || "();&|".contains(character))
            .filter(|word| !word.is_empty())
            .collect();
        if words
            .iter()
            .any(|word| word.trim_matches('"').ends_with("gradlew") || *word == "gradle")
        {
            return true;
        }
        if let Some(position) = words.iter().position(|word| *word == "just")
            && let Some(name) = words.get(position + 1)
        {
            let arguments: Vec<String> = words
                .iter()
                .skip(position + 2)
                .map(|argument| argument.trim_matches(['"', '\'']).to_owned())
                .collect();
            if self.recipe_reaches_gradle(name, &arguments, visited) {
                return true;
            }
        }
        words
            .iter()
            .filter_map(|word| self.script_named(word, directory))
            .any(|script| self.script_reaches_gradle(&script, visited))
    }

    fn recipe_reaches_gradle(
        &self,
        name: &str,
        arguments: &[String],
        visited: &mut BTreeSet<String>,
    ) -> bool {
        let Some(recipe) = self.recipes.get(name) else {
            return false;
        };
        if !visited.insert(format!("{name} {}", arguments.join(" "))) {
            return false;
        }
        let bound = recipe.bind(arguments);
        let body: Vec<String> = recipe
            .body
            .iter()
            .map(|line| substitute(line, &bound))
            .collect();
        if arms_taken(&body)
            .iter()
            .any(|line| self.line_reaches_gradle(line, &self.root, visited))
        {
            return true;
        }
        recipe.dependencies.iter().any(|dependency| {
            dependency.split_first().is_some_and(|(called, given)| {
                let given: Vec<String> =
                    given.iter().map(|word| substitute(word, &bound)).collect();
                self.recipe_reaches_gradle(called, &given, visited)
            })
        })
    }

    /// The shell script a word of a command line names, searched for where the command runs, from the root of
    /// the repository, and beside the script that names it, as `"$here/build-maven.sh"` does. A script that is a
    /// test of another stands a Gradle in for the real one and is not followed.
    fn script_named(&self, word: &str, directory: &Path) -> Option<PathBuf> {
        let word = word.trim_matches(['"', '\'']);
        let base = Path::new(word).file_name()?;
        let is_script = Path::new(word)
            .extension()
            .is_some_and(|extension| extension == "sh");
        if !is_script || base.to_string_lossy().ends_with("-test.sh") {
            return None;
        }
        [
            directory.join(word),
            self.root.join(word),
            directory.join(base),
        ]
        .into_iter()
        .find(|candidate| candidate.is_file())
    }

    fn script_reaches_gradle(&self, script: &Path, visited: &mut BTreeSet<String>) -> bool {
        if !visited.insert(script.display().to_string()) {
            return false;
        }
        let Ok(body) = fs::read_to_string(script) else {
            return false;
        };
        let directory = script.parent().unwrap_or(&self.root);
        body.lines()
            .any(|line| self.line_reaches_gradle(line, directory, visited))
    }
}

impl Recipe {
    /// The arguments of a call, as the values of the parameters: the first of them each, and the rest of the line
    /// for a variadic one.
    fn bind(&self, arguments: &[String]) -> BTreeMap<String, String> {
        self.parameters
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let value = if name.starts_with('*') || name.starts_with('+') {
                    arguments
                        .iter()
                        .skip(index)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(" ")
                } else {
                    arguments.get(index).cloned().unwrap_or_default()
                };
                (name.trim_start_matches(['*', '+']).to_owned(), value)
            })
            .collect()
    }
}

fn substitute(line: &str, bound: &BTreeMap<String, String>) -> String {
    bound.iter().fold(line.to_owned(), |line, (name, value)| {
        line.replace(&format!("{{{{{name}}}}}"), value)
    })
}

/// The matrix of the cell put into a command: `${{ matrix.<key> }}` is the cell's value for the key.
fn put_in(line: &str, cell: &Cell) -> String {
    cell.iter().fold(line.to_owned(), |line, (key, value)| {
        line.replace(&format!("${{{{ matrix.{key} }}}}"), value)
    })
}

/// The lines of a recipe's body that run for the word its `case` is on: the lines outside any `case`, and the
/// lines of the one arm whose pattern is the word, or `*`.
fn arms_taken(body: &[String]) -> Vec<String> {
    let mut taken = Vec::new();
    let mut word: Option<String> = None;
    let mut inside_arm = true;
    for line in body {
        let trimmed = line.trim();
        if let Some(on) = trimmed
            .strip_prefix("case \"")
            .and_then(|rest| rest.strip_suffix("\" in"))
        {
            word = Some(on.to_owned());
            inside_arm = false;
            continue;
        }
        if trimmed == "esac" {
            word = None;
            inside_arm = true;
            continue;
        }
        let Some(on) = &word else {
            taken.push(trimmed.to_owned());
            continue;
        };
        let mut rest = trimmed;
        if let Some((pattern, after)) = trimmed.split_once(')')
            && pattern
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || "_*|-".contains(character))
        {
            inside_arm = pattern
                .split('|')
                .any(|alternative| alternative == on || alternative == "*");
            rest = after;
        }
        if inside_arm {
            taken.push(rest.trim().trim_end_matches(";;").trim().to_owned());
        }
        if trimmed.ends_with(";;") {
            inside_arm = false;
        }
    }
    taken
}

/// The recipes of a justfile: each with the parameters it names, the recipes it depends on (with the arguments
/// given in parentheses), and the lines of its body.
fn recipes_of(justfile: &str) -> BTreeMap<String, Recipe> {
    let mut recipes = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in justfile.lines() {
        if line.starts_with(char::is_alphabetic) {
            current = None;
            let Some((head, dependencies)) = line.split_once(':') else {
                continue;
            };
            if dependencies.starts_with('=') || head.contains(" :=") {
                continue;
            }
            let mut words = head.split_whitespace();
            let Some(name) = words.next() else {
                continue;
            };
            let parameters = words
                .map(|word| word.split('=').next().unwrap_or(word).to_owned())
                .collect();
            recipes.insert(
                name.to_owned(),
                Recipe {
                    parameters,
                    dependencies: dependencies_of(dependencies),
                    body: Vec::new(),
                },
            );
            current = Some(name.to_owned());
        } else if (line.starts_with(' ') || line.starts_with('\t'))
            && let Some(recipe) = current.as_ref().and_then(|name| recipes.get_mut(name))
        {
            recipe.body.push(line.trim().to_owned());
        } else if !line.trim().is_empty() {
            current = None;
        }
    }
    recipes
}

/// The recipes a recipe depends on, each with the arguments it is given: `a (b "c")` is `[a]` and `[b, c]`.
fn dependencies_of(text: &str) -> Vec<Vec<String>> {
    let mut found = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('(') {
            let (inside, tail) = after.split_once(')').unwrap_or((after, ""));
            found.push(
                inside
                    .split_whitespace()
                    .map(|word| word.trim_matches('"').to_owned())
                    .collect(),
            );
            rest = tail.trim_start();
        } else {
            let (word, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            found.push(vec![word.to_owned()]);
            rest = tail.trim_start();
        }
    }
    found
}

/// The builds a job starts for one pull-request event: its cells in which a step runs Gradle.
fn builds_of_job(id: &str, job: &Value, reach: &Reach) -> Result<usize, Failure> {
    if job.get("uses").is_some() {
        return Err(format!(
            "`{id}` calls a reusable workflow, whose Gradle builds this count does not read"
        )
        .into());
    }
    if let Some(local) = steps(job)
        .into_iter()
        .map(|step| text(step, "uses"))
        .find(|uses| uses.starts_with("./"))
    {
        return Err(format!(
            "`{id}` uses the local action {local}, whose Gradle builds this count does not read"
        )
        .into());
    }
    let mut builds = 0;
    for cell in cells_of(id, job)? {
        let mut runs = false;
        for step in steps(job) {
            if reach.run_reaches_gradle(text(step, "run"), &cell) && holds(text(step, "if"), &cell)?
            {
                runs = true;
            }
        }
        builds += usize::from(runs);
    }
    Ok(builds)
}

fn builds_started_by(name: &str, yaml: &str) -> Result<Builds, Failure> {
    let workflow = parse(yaml)?;
    let mut found = Builds::new();
    if !runs_on_pull_requests(&workflow) {
        return Ok(found);
    }
    let reach = Reach::of_the_repository()?;
    for (id, job) in jobs(&workflow) {
        if !starts_on_a_pull_request(job) {
            continue;
        }
        let builds = builds_of_job(&format!("{name}/{id}"), job, &reach)?;
        if builds > 0 {
            found.insert(format!("{name}/{id}"), builds);
        }
    }
    Ok(found)
}

fn builds_of_files(files: &[(String, String)]) -> Result<Builds, Failure> {
    let mut builds = Builds::new();
    for (name, yaml) in files {
        builds.extend(builds_started_by(name, yaml)?);
    }
    Ok(builds)
}

fn builds_of_the_repository() -> Result<Builds, Failure> {
    builds_of_files(&workflow_files(&root().join(".github/workflows"))?)
}

/// The two workflows of the repository with `extra` appended to the jobs of `ci`.
fn files_with(extra: &str) -> Result<Vec<(String, String)>, Failure> {
    Ok(vec![
        ("ci".to_owned(), format!("{}{extra}", workflow("ci.yml")?)),
        ("release".to_owned(), workflow("release.yml")?),
    ])
}

fn pinned() -> Builds {
    BUILDS
        .iter()
        .map(|(job, count)| ((*job).to_owned(), *count))
        .collect()
}

/// What differs between the builds found and the builds pinned, one line per job, empty when they agree.
fn differences(found: &Builds, pinned: &Builds) -> Vec<String> {
    let mut lines = Vec::new();
    for (job, count) in found {
        match pinned.get(job) {
            None => lines.push(format!(
                "`{job}` is a new Gradle job, starting {count} build(s) of one pull-request event"
            )),
            Some(allowed) if count > allowed => lines.push(format!(
                "`{job}` starts {count} Gradle builds and {allowed} are pinned"
            )),
            Some(allowed) if count < allowed => lines.push(format!(
                "`{job}` starts {count} Gradle builds and {allowed} are pinned: lower the pin"
            )),
            Some(_) => {}
        }
    }
    for job in pinned.keys().filter(|job| !found.contains_key(*job)) {
        lines.push(format!(
            "`{job}` is pinned and no longer starts a Gradle build: remove the pin"
        ));
    }
    lines
}

#[test]
fn the_pull_request_event_starts_the_pinned_gradle_builds_and_no_more() -> Result<(), Failure> {
    let found = builds_of_the_repository()?;

    assert!(
        !found.is_empty(),
        "no Gradle job was found in any workflow, so the count below asks about nothing"
    );
    assert_eq!(
        differences(&found, &pinned()),
        Vec::<String>::new(),
        "the Gradle builds of one pull-request event are {} and the pin is {}",
        found.values().sum::<usize>(),
        pinned().values().sum::<usize>()
    );
    Ok(())
}

fn only_difference(extra: &str) -> Result<Vec<String>, Failure> {
    Ok(differences(
        &builds_of_files(&files_with(extra)?)?,
        &pinned(),
    ))
}

fn new_job(builds: usize) -> Vec<String> {
    vec![format!(
        "`ci/extra` is a new Gradle job, starting {builds} build(s) of one pull-request event"
    )]
}

#[test]
fn a_gradle_job_added_to_a_workflow_is_reported_by_name() -> Result<(), Failure> {
    let extra = "
  extra:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/setup-java@v6
      - run: ./gradlew build
";
    assert_eq!(only_difference(extra)?, new_job(1));

    let in_release = vec![
        ("ci".to_owned(), workflow("ci.yml")?),
        (
            "release".to_owned(),
            format!("{}{extra}", workflow("release.yml")?),
        ),
    ];
    assert_eq!(
        differences(&builds_of_files(&in_release)?, &pinned()),
        vec![
            "`release/extra` is a new Gradle job, starting 1 build(s) of one pull-request event"
                .to_owned()
        ]
    );
    Ok(())
}

/// The runners' images ship a JDK with `JAVA_HOME` set, so a job that sets none up runs Gradle all the same; the
/// e2e job did, three times per event, from the commit that built the Java fixtures until the one that set a JDK up.
#[test]
fn a_job_that_runs_gradle_without_setting_up_a_jdk_is_counted() -> Result<(), Failure> {
    for run in [
        "./gradlew build",
        "(cd sdks/java && ./gradlew --warning-mode=fail ready)",
        "just ready-java",
        "just polyglot-fixtures",
        "scripts/release/build-maven.sh \"$RUNNER_TEMP/maven\"",
        "scripts/release/package-maven.sh \"$RUNNER_TEMP/maven\"",
        "just sdk-conformance java",
    ] {
        let extra = format!(
            "
  extra:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      - run: {run}
"
        );
        assert_eq!(only_difference(&extra)?, new_job(1), "{run}");
    }
    Ok(())
}

/// The other direction of the same test: a run that reaches no Gradle is no build, which is only read as a
/// verdict because the test above shows that a run that reaches one is counted.
#[test]
fn a_job_that_runs_nothing_that_reaches_gradle_is_not_counted() -> Result<(), Failure> {
    for run in [
        "just fmt-check",
        "just release-scripts",
        "just sdk-conformance rust",
        "just sdk-conformance python",
        "sdks/python/scripts/build-fixtures.sh",
        "echo gradlewish",
    ] {
        let extra = format!(
            "
  extra:
    runs-on: ubuntu-latest
    steps:
      - run: {run}
"
        );
        assert_eq!(only_difference(&extra)?, Vec::<String>::new(), "{run}");
    }
    Ok(())
}

#[test]
fn a_matrix_that_grows_is_reported_for_the_builds_it_adds() -> Result<(), Failure> {
    let ci = workflow("ci.yml")?;
    let wider = ci.replacen("java: [21]", "java: [21, 25]", 1);
    assert_ne!(
        wider, ci,
        "the ready-java matrix is not the one the test widens"
    );
    let files = vec![
        ("ci".to_owned(), wider),
        ("release".to_owned(), workflow("release.yml")?),
    ];

    assert_eq!(
        differences(&builds_of_files(&files)?, &pinned()),
        vec!["`ci/ready-java` starts 2 Gradle builds and 1 are pinned".to_owned()]
    );
    Ok(())
}

#[test]
fn the_cells_of_a_matrix_are_its_axes_less_exclude_and_plus_include() -> Result<(), Failure> {
    for (matrix, cells) in [
        ("lang: [a, b]\n        os: [x, y, z]", 6),
        (
            "include:\n          - lang: a\n          - lang: b\n          - lang: c",
            3,
        ),
        ("lang: [a, b, c]\n        exclude:\n          - lang: b", 2),
        ("lang: [a, b]\n        include:\n          - lang: c", 3),
        (
            "lang: [a, b]\n        include:\n          - lang: a\n            extra: x",
            2,
        ),
        (
            "lang: [a, b]\n        os: [x, y]\n        exclude:\n          - lang: a\n            os: x",
            3,
        ),
    ] {
        let extra = format!(
            "
  extra:
    runs-on: ubuntu-latest
    strategy:
      matrix:
        {matrix}
    steps:
      - run: ./gradlew build
"
        );
        assert_eq!(only_difference(&extra)?, new_job(cells), "{matrix}");
    }
    Ok(())
}

#[test]
fn a_matrix_that_is_an_expression_fails_the_count_and_is_never_counted_as_none()
-> Result<(), Failure> {
    for matrix in [
        "matrix: ${{ fromJSON(needs.plan.outputs.matrix) }}",
        "matrix:\n        lang: ${{ fromJSON(needs.plan.outputs.langs) }}",
    ] {
        let extra = format!(
            "
  extra:
    runs-on: ubuntu-latest
    strategy:
      {matrix}
    steps:
      - run: ./gradlew build
"
        );
        let Err(failure) = builds_of_files(&files_with(&extra)?) else {
            return Err(format!("a matrix that is an expression was counted: {matrix}").into());
        };
        assert!(
            failure.to_string().contains("is an expression"),
            "{matrix}: {failure}"
        );
    }
    Ok(())
}

#[test]
fn a_step_held_to_some_cells_of_the_matrix_counts_those_cells() -> Result<(), Failure> {
    for (condition, cells) in [
        ("matrix.lang == 'a'", 1),
        ("matrix.lang != 'a'", 2),
        ("matrix.lang == 'a' || matrix.lang == 'b'", 2),
        ("matrix.lang != 'a' && matrix.lang != 'b'", 1),
    ] {
        let extra = format!(
            "
  extra:
    runs-on: ubuntu-latest
    strategy:
      matrix:
        lang: [a, b, c]
    steps:
      - run: ./gradlew build
        if: {condition}
"
        );
        assert_eq!(only_difference(&extra)?, new_job(cells), "{condition}");
    }
    Ok(())
}

#[test]
fn a_condition_the_count_cannot_read_fails_it() -> Result<(), Failure> {
    let extra = "
  extra:
    runs-on: ubuntu-latest
    steps:
      - run: ./gradlew build
        if: contains(github.event.pull_request.labels.*.name, 'java')
";
    let Err(failure) = builds_of_files(&files_with(extra)?) else {
        return Err("a condition that cannot be read was taken as true or as false".into());
    };
    assert!(
        failure.to_string().contains("is not one this count reads"),
        "{failure}"
    );
    Ok(())
}

#[test]
fn a_pull_request_is_found_however_the_events_are_written() -> Result<(), Failure> {
    let job = "
jobs:
  extra:
    runs-on: ubuntu-latest
    steps:
      - run: ./gradlew build
";
    for (events, starts) in [
        ("on:\n  pull_request:\n  push:", true),
        ("on: [push, pull_request]", true),
        ("on: pull_request", true),
        ("on:\n  pull_request_target:", true),
        ("on:\n  push:\n    branches: [master]", false),
        ("on: [push, schedule]", false),
        ("on: push", false),
    ] {
        let found = builds_started_by("extra-workflow", &format!("{events}\n{job}"))?;
        let expected: Builds = if starts {
            [("extra-workflow/extra".to_owned(), 1)].into()
        } else {
            Builds::new()
        };
        assert_eq!(found, expected, "{events}");
    }
    Ok(())
}

/// Written to a directory of its own, because the files read are whatever the directory holds.
#[test]
fn a_workflow_file_beside_the_two_is_read_too() -> Result<(), Failure> {
    let directory = std::env::temp_dir().join(format!(
        "ostrel-gradle-fan-out-{}-{}",
        std::process::id(),
        "a_workflow_file_beside_the_two_is_read_too"
    ));
    fs::create_dir_all(&directory)?;
    fs::write(
        directory.join("nightly.yml"),
        "on: [pull_request]\njobs:\n  gradle:\n    runs-on: ubuntu-latest\n    steps:\n      - run: ./gradlew build\n",
    )?;
    fs::write(directory.join("notes.txt"), "not a workflow")?;

    let files = workflow_files(&directory)?;
    fs::remove_dir_all(&directory)?;

    assert_eq!(
        files
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["nightly"]
    );
    assert_eq!(
        builds_of_files(&files)?,
        Builds::from([("nightly/gradle".to_owned(), 1)])
    );
    let in_the_repository = workflow_files(&root().join(".github/workflows"))?;
    assert!(
        ["ci", "release"]
            .iter()
            .all(|name| in_the_repository.iter().any(|(found, _)| found == name)),
        "the repository's own workflows were not found: {:?}",
        in_the_repository
            .iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>()
    );
    Ok(())
}

#[test]
fn a_job_that_calls_what_the_count_does_not_read_fails_it() -> Result<(), Failure> {
    for (extra, said) in [
        (
            "
  extra:
    uses: ./.github/workflows/build.yml
",
            "calls a reusable workflow",
        ),
        (
            "
  extra:
    runs-on: ubuntu-latest
    steps:
      - uses: ./.github/actions/build
",
            "uses the local action",
        ),
    ] {
        let Err(failure) = builds_of_files(&files_with(extra)?) else {
            return Err(format!("a job the count cannot read was counted:{extra}").into());
        };
        assert!(failure.to_string().contains(said), "{failure}");
    }
    Ok(())
}

#[test]
fn a_job_only_a_tag_or_a_dispatch_starts_is_not_a_build_of_a_pull_request() -> Result<(), Failure> {
    let extra = "
  tag-only:
    if: github.event_name == 'push' && github.ref_type == 'tag'
    steps:
      - run: ./gradlew build
";
    let files = vec![
        ("ci".to_owned(), workflow("ci.yml")?),
        (
            "release".to_owned(),
            format!("{}{extra}", workflow("release.yml")?),
        ),
    ];

    assert_eq!(
        differences(&builds_of_files(&files)?, &pinned()),
        Vec::<String>::new()
    );
    Ok(())
}

#[test]
fn a_job_that_stops_running_gradle_leaves_a_stale_pin() -> Result<(), Failure> {
    let ci = workflow("ci.yml")?;
    let without = ci.replacen("- run: just ready-java", "- run: just fmt-check", 1);
    assert_ne!(
        without, ci,
        "the ready-java job does not run the recipe the test replaces"
    );
    let files = vec![
        ("ci".to_owned(), without),
        ("release".to_owned(), workflow("release.yml")?),
    ];

    assert_eq!(
        differences(&builds_of_files(&files)?, &pinned()),
        vec![
            "`ci/ready-java` is pinned and no longer starts a Gradle build: remove the pin"
                .to_owned()
        ]
    );
    Ok(())
}

/// Every Gradle job sets up the JDK it runs on, and restores the dependencies of the last run and not nothing:
/// `setup-gradle` restores the most recent entry of the same job when no entry is exact, and then of any job on
/// the same runner, where the `cache: gradle` of `setup-java` restores only the entry its key names exactly and so
/// starts cold on the run that changes a version. The two must not both manage the Gradle home.
fn violations(name: &str, yaml: &str) -> Result<Vec<String>, Failure> {
    let workflow = parse(yaml)?;
    let reach = Reach::of_the_repository()?;
    let mut found = Vec::new();
    if !runs_on_pull_requests(&workflow) {
        return Ok(found);
    }
    for (id, job) in jobs(&workflow) {
        let job_name = format!("{name}/{id}");
        if !starts_on_a_pull_request(job) || builds_of_job(&job_name, job, &reach)? == 0 {
            continue;
        }
        let steps = steps(job);
        let position_of = |action: &str| {
            steps
                .iter()
                .position(|step| text(step, "uses").starts_with(action))
        };
        let Some(jdk) = position_of(JDK_SETUP) else {
            found.push(format!(
                "`{job_name}` runs Gradle and does not set up the JDK it runs on"
            ));
            continue;
        };
        let Some(gradle) = position_of(GRADLE_SETUP) else {
            found.push(format!(
                "`{job_name}` runs Gradle and has no `setup-gradle` step"
            ));
            continue;
        };
        let (Some(jdk_step), Some(gradle_step)) = (steps.get(jdk), steps.get(gradle)) else {
            continue;
        };
        if gradle < jdk {
            found.push(format!(
                "`{job_name}` sets up Gradle before it sets up the JDK"
            ));
        }
        if steps
            .get(jdk..gradle)
            .is_some_and(|between| between.iter().any(|step| step.get("run").is_some()))
        {
            found.push(format!(
                "`{job_name}` runs a command between the JDK and `setup-gradle`, before the cache is restored"
            ));
        }
        if text(jdk_step, "if") != text(gradle_step, "if") {
            found.push(format!(
                "`{job_name}` sets up the JDK and `setup-gradle` under different conditions"
            ));
        }
        if jdk_step
            .get("with")
            .and_then(|with| with.get("cache"))
            .is_some()
        {
            found.push(format!(
                "`{job_name}` caches the Gradle home twice: `setup-java` has a `cache`"
            ));
        }
        for step in steps
            .iter()
            .filter(|step| text(step, "uses").starts_with(CACHE_ACTION))
        {
            let path = step
                .get("with")
                .and_then(|with| with.get("path"))
                .map(scalar)
                .unwrap_or_default();
            if path.contains(".gradle") {
                found.push(format!(
                    "`{job_name}` caches the Gradle home twice: `actions/cache` has a path in `.gradle`"
                ));
            }
        }
        let with = gradle_step.get("with");
        for (key, forbidden) in [
            ("cache-provider", "basic"),
            ("cache-provider", "external"),
            ("cache-disabled", "true"),
            ("cache-write-only", "true"),
            ("gradle-home-cache-strict-match", "true"),
        ] {
            let value = with.and_then(|with| with.get(key)).map(scalar);
            if value.as_deref() == Some(forbidden) {
                found.push(format!(
                    "`{job_name}` sets `{key}: {forbidden}`, which gives up the restore keys"
                ));
            }
        }
    }
    Ok(found)
}

#[test]
fn every_gradle_job_restores_the_gradle_home_by_restore_keys() -> Result<(), Failure> {
    let mut found = Vec::new();
    for (name, yaml) in workflow_files(&root().join(".github/workflows"))? {
        found.extend(violations(&name, &yaml)?);
    }

    assert_eq!(found, Vec::<String>::new());
    Ok(())
}

#[test]
fn a_gradle_job_that_caches_by_setup_java_or_without_setup_gradle_is_reported()
-> Result<(), Failure> {
    let on = "on: pull_request\njobs:";
    let bare = "
  bare:
    steps:
      - uses: actions/setup-java@v6
        with:
          cache: gradle
      - run: ./gradlew build
";
    let without_a_jdk = "
  nojdk:
    steps:
      - run: ./gradlew build
";
    let with_both = "
  both:
    steps:
      - uses: actions/setup-java@v6
        with:
          cache: gradle
      - uses: gradle/actions/setup-gradle@v6
        with:
          cache-provider: basic
      - run: ./gradlew build
";
    let on_different_legs = "
  legs:
    strategy:
      matrix:
        lang: [java, ts]
    steps:
      - uses: actions/setup-java@v6
        if: matrix.lang == 'java'
      - uses: gradle/actions/setup-gradle@v6
      - run: ./gradlew build
        if: matrix.lang == 'java'
";

    assert_eq!(
        violations("ci", &format!("{on}{bare}"))?,
        vec!["`ci/bare` runs Gradle and has no `setup-gradle` step".to_owned()]
    );
    assert_eq!(
        violations("ci", &format!("{on}{without_a_jdk}"))?,
        vec!["`ci/nojdk` runs Gradle and does not set up the JDK it runs on".to_owned()]
    );
    assert_eq!(
        violations("ci", &format!("{on}{with_both}"))?,
        vec![
            "`ci/both` caches the Gradle home twice: `setup-java` has a `cache`".to_owned(),
            "`ci/both` sets `cache-provider: basic`, which gives up the restore keys".to_owned(),
        ]
    );
    assert_eq!(
        violations("ci", &format!("{on}{on_different_legs}"))?,
        vec!["`ci/legs` sets up the JDK and `setup-gradle` under different conditions".to_owned()]
    );
    Ok(())
}

#[test]
fn a_command_between_the_jdk_and_setup_gradle_is_reported() -> Result<(), Failure> {
    let early = "on: pull_request
jobs:
  early:
    steps:
      - uses: actions/setup-java@v6
      - run: ./gradlew --version
      - uses: gradle/actions/setup-gradle@v6
";
    assert_eq!(
        violations("ci", early)?,
        vec!["`ci/early` runs a command between the JDK and `setup-gradle`, before the cache is restored".to_owned()]
    );
    Ok(())
}

#[test]
fn the_recipe_a_run_names_is_followed_with_the_arguments_it_is_given() -> Result<(), Failure> {
    let reach = Reach::of_the_repository()?;
    let nothing = Cell::new();

    assert!(reach.run_reaches_gradle("just sdk-conformance java", &nothing));
    assert!(!reach.run_reaches_gradle("just sdk-conformance rust", &nothing));
    assert!(!reach.run_reaches_gradle("just sdk-conformance ts", &nothing));
    assert!(reach.run_reaches_gradle(
        "just sdk-conformance ${{ matrix.lang }}",
        &Cell::from([("lang".to_owned(), "java".to_owned())])
    ));
    assert!(!reach.run_reaches_gradle(
        "just sdk-conformance ${{ matrix.lang }}",
        &Cell::from([("lang".to_owned(), "python".to_owned())])
    ));
    assert!(reach.run_reaches_gradle("just ready-all", &nothing));
    Ok(())
}

#[test]
fn a_job_named_as_a_consumer_is_held_to_the_same_rule_as_every_other_gradle_job()
-> Result<(), Failure> {
    let job = |id: &str| {
        format!(
            "on: pull_request\njobs:\n  {id}:\n    steps:\n      - uses: actions/setup-java@v6\n      - run: ./gradlew build\n"
        )
    };

    assert_eq!(
        violations("ci", &job("consumers-java"))?,
        ["`ci/consumers-java` runs Gradle and has no `setup-gradle` step"]
    );
    assert_eq!(
        violations("ci", &job("other"))?,
        ["`ci/other` runs Gradle and has no `setup-gradle` step"]
    );
    Ok(())
}

#[test]
fn a_job_that_gains_a_second_cache_of_the_gradle_home_is_reported() -> Result<(), Failure> {
    let on = "on: pull_request\njobs:";
    let by_setup_java = "
  consumers-java:
    steps:
      - uses: actions/setup-java@v6
        with:
          cache: gradle
      - uses: gradle/actions/setup-gradle@v6
      - run: ./gradlew build
";
    let by_actions_cache = "
  ready:
    steps:
      - uses: actions/setup-java@v6
      - uses: gradle/actions/setup-gradle@v6
      - uses: actions/cache@v4
        with:
          path: |
            ~/.cargo
            ~/.gradle/caches
          key: gradle
      - run: ./gradlew build
";
    let by_an_unrelated_cache = "
  ready:
    steps:
      - uses: actions/setup-java@v6
      - uses: gradle/actions/setup-gradle@v6
      - uses: actions/cache@v4
        with:
          path: ~/.cargo
          key: cargo
      - run: ./gradlew build
";

    assert_eq!(
        violations("ci", &format!("{on}{by_setup_java}"))?,
        ["`ci/consumers-java` caches the Gradle home twice: `setup-java` has a `cache`"]
    );
    assert_eq!(
        violations("ci", &format!("{on}{by_actions_cache}"))?,
        ["`ci/ready` caches the Gradle home twice: `actions/cache` has a path in `.gradle`"]
    );
    assert_eq!(
        violations("ci", &format!("{on}{by_an_unrelated_cache}"))?,
        Vec::<String>::new()
    );
    Ok(())
}
