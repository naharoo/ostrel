//! What CI must keep true of the conformance suite: every language the `sdk-conformance` recipe can play is a
//! leg of the job, with the runtime that language needs. A port whose driver exists and whose leg does not is
//! a port nobody plays, and the job stays green while saying nothing about it.
//!
//! The languages are read from the recipe's own `case` arms rather than listed here, so that the list cannot
//! drift from what the recipe accepts; and the arms are asserted to be the ones expected before they are used,
//! because a parse that found nothing would satisfy every rule below.

use std::collections::BTreeSet;
use std::error::Error;

use serde_json::Value;

const CI: &str = include_str!("../../.github/workflows/ci.yml");
const JUSTFILE: &str = include_str!("../../justfile");

/// The recipe whose arms name the languages, and the job that must play each of them.
const RECIPE: &str = "sdk-conformance lang *args:";
const JOB: &str = "sdk-conformance";

/// The language whose runtime the job already has from `rustup`, so it needs no setup step of its own.
const NEEDS_NO_SETUP: &str = "rust";

/// Which action provides each language's runtime.
const SETUP: [(&str, &str); 3] = [
    ("ts", "actions/setup-node"),
    ("python", "actions/setup-python"),
    ("java", "actions/setup-java"),
];

fn languages_of_the_recipe() -> Result<BTreeSet<String>, Box<dyn Error>> {
    let body = JUSTFILE
        .split_once(RECIPE)
        .ok_or_else(|| format!("the justfile has no `{RECIPE}` recipe"))?
        .1;
    Ok(body
        .lines()
        .take_while(|line| line.trim_start() != "esac")
        .filter_map(|line| {
            let arm = line.trim_start();
            let name = arm.split_once(')')?.0;
            (!name.is_empty()
                && name.chars().all(|character| character.is_ascii_lowercase())
                && arm.starts_with(name))
            .then(|| name.to_owned())
        })
        .collect())
}

fn job_of(name: &str) -> Result<Value, Box<dyn Error>> {
    let workflow: Value = serde_saphyr::from_str(CI)?;
    Ok(workflow
        .get("jobs")
        .and_then(|jobs| jobs.get(name))
        .ok_or_else(|| format!("the workflow has no `{name}` job"))?
        .clone())
}

fn steps_of(job: &Value) -> Vec<Value> {
    job.get("steps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// A YAML scalar as the word it holds: `21` and `"21"` are one version written two ways, and a rule about
/// versions that reads them as different reports a difference nobody made.
fn scalar(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), ToOwned::to_owned)
}

fn text(step: &Value, key: &str) -> String {
    step.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The arms the recipe is expected to have, asserted before anything is derived from them: an arm the parse
/// misses would otherwise be a language the rules below never ask about.
#[test]
fn the_recipe_names_the_four_ported_languages() -> Result<(), Box<dyn Error>> {
    let languages = languages_of_the_recipe()?;

    assert_eq!(
        languages,
        ["java", "python", "rust", "ts"]
            .iter()
            .map(|language| (*language).to_owned())
            .collect::<BTreeSet<String>>(),
        "the languages read from the recipe are not the ones expected, so every rule derived from them is \
         asking about the wrong set"
    );
    Ok(())
}

#[test]
fn every_language_the_recipe_plays_is_a_leg_of_the_job() -> Result<(), Box<dyn Error>> {
    let languages = languages_of_the_recipe()?;
    let job = job_of(JOB)?;
    let legs: BTreeSet<String> = job
        .get("strategy")
        .and_then(|strategy| strategy.get("matrix"))
        .and_then(|matrix| matrix.get("lang"))
        .and_then(Value::as_array)
        .ok_or("the job has no `lang` matrix")?
        .iter()
        .filter_map(|leg| leg.as_str().map(ToOwned::to_owned))
        .collect();

    assert_eq!(
        legs, languages,
        "the languages CI plays and the languages the recipe accepts differ"
    );
    Ok(())
}

#[test]
fn every_leg_but_rust_sets_up_the_runtime_of_its_own_language() -> Result<(), Box<dyn Error>> {
    let job = job_of(JOB)?;
    let steps = steps_of(&job);

    for (language, action) in SETUP {
        let setup = steps
            .iter()
            .find(|step| text(step, "uses").starts_with(&format!("{action}@")))
            .ok_or_else(|| {
                format!("the job has no `{action}` step, so `{language}` has no runtime")
            })?;
        assert_eq!(
            text(setup, "if"),
            format!("matrix.lang == '{language}'"),
            "the `{action}` step of `{language}` is not held to that leg"
        );
    }

    assert!(
        !steps
            .iter()
            .any(|step| text(step, "if").contains(NEEDS_NO_SETUP)),
        "`{NEEDS_NO_SETUP}` needs no setup step of its own and must not have one held to its leg"
    );
    Ok(())
}

/// The Java floor has one home. A conformance leg on a different JDK from the gate's would prove the scenarios
/// on a runtime nothing else tests.
#[test]
fn the_java_leg_runs_the_jdk_the_java_gate_runs() -> Result<(), Box<dyn Error>> {
    let gate = job_of("ready-java")?;
    let floor = gate
        .get("strategy")
        .and_then(|strategy| strategy.get("matrix"))
        .and_then(|matrix| matrix.get("java"))
        .and_then(Value::as_array)
        .and_then(|versions| versions.first())
        .map(scalar)
        .ok_or("the `ready-java` job has no `java` matrix")?;

    let job = job_of(JOB)?;
    let setup = steps_of(&job)
        .into_iter()
        .find(|step| text(step, "uses").starts_with("actions/setup-java@"))
        .ok_or("the conformance job has no `actions/setup-java` step")?;
    let version = setup
        .get("with")
        .and_then(|with| with.get("java-version"))
        .map(scalar)
        .ok_or("the `actions/setup-java` step pins no `java-version`")?;

    assert_eq!(
        version, floor,
        "the conformance leg and the Java gate run different JDKs"
    );
    Ok(())
}

/// `ready-all` is the local aggregate of what CI runs, and the one command a contributor is told plays
/// everything: a language missing from it is a language nobody plays before pushing either.
#[test]
fn ready_all_plays_the_conformance_suite_of_every_language() -> Result<(), Box<dyn Error>> {
    let recipe = JUSTFILE
        .split_once("\nready-all:")
        .ok_or("the justfile has no `ready-all` recipe")?
        .1
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned();

    for language in languages_of_the_recipe()? {
        assert!(
            recipe.contains(&format!("(sdk-conformance \"{language}\")")),
            "`ready-all` does not play the conformance suite of `{language}`: {recipe}"
        );
    }
    Ok(())
}

/// Which `just` recipes end up running `protoc`, and whether every job that runs one installs it. A recipe
/// reaches `protoc` through layers of its own — a shell script, an npm script, a script those call — so the
/// answer is resolved through those layers rather than listed, because a list is what was already wrong: the
/// `ready-ts` job's own comment said it installed "the same pinned protoc every other job installs", and it did
/// not.
mod protoc {
    use std::collections::{BTreeMap, BTreeSet};
    use std::error::Error;
    use std::fs;
    use std::path::{Path, PathBuf};

    use serde_json::Value;

    use super::{CI, JUSTFILE, job_of, steps_of, text};

    /// The Gradle build resolves a `protoc` of its own into its build directory — the cold run's artefacts name
    /// the executable it downloads — so a recipe that only calls `./gradlew` needs none on the path, which is
    /// why the resolution below does not follow Gradle tasks.
    const NOT_FOLLOWED: &str = "./gradlew";

    fn root() -> PathBuf {
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/.."))
    }

    /// The recipes of the justfile, each as the lines of its body.
    fn recipes() -> BTreeMap<String, Vec<String>> {
        let mut recipes = BTreeMap::new();
        let mut current: Option<String> = None;
        for line in JUSTFILE.lines() {
            if line.starts_with(char::is_alphabetic) {
                current = line
                    .split_once(':')
                    .map(|(head, _rest)| head.split_whitespace().next().unwrap_or(head).to_owned());
                if let Some(name) = &current {
                    recipes.entry(name.clone()).or_insert_with(Vec::new);
                }
            } else if line.starts_with(' ') || line.starts_with('\t') {
                if let Some(name) = &current {
                    recipes
                        .entry(name.clone())
                        .or_insert_with(Vec::new)
                        .push(line.trim().to_owned());
                }
            } else {
                current = None;
            }
        }
        recipes
    }

    /// Where a line runs, after any `cd <dir> &&` it begins with.
    fn directory_of(line: &str, from: &Path) -> PathBuf {
        line.strip_prefix("cd ")
            .and_then(|rest| rest.split_whitespace().next())
            .map_or_else(|| from.to_path_buf(), |dir| from.join(dir))
    }

    /// The files and npm scripts a line reaches, each with the directory it would run in.
    fn reached_by(line: &str, from: &Path) -> Vec<(PathBuf, String)> {
        let here = directory_of(line, from);
        let mut reached = Vec::new();

        for token in line.split(|character: char| character.is_whitespace() || character == '\'') {
            let candidate = token.trim_matches(|character| character == '"' || character == '`');
            if ["sh", "mjs", "js", "py"]
                .iter()
                .any(|extension| candidate.ends_with(&format!(".{extension}")))
            {
                for base in [here.clone(), root()] {
                    let path = base.join(candidate);
                    if path.is_file() {
                        if let Ok(text) = fs::read_to_string(&path) {
                            let directory = path.parent().map_or(base, Path::to_path_buf);
                            reached.push((directory, text));
                        }
                        break;
                    }
                }
            }
        }

        let mut rest = line;
        while let Some((_before, after)) = rest.split_once("npm run ") {
            rest = after;
            let script = after
                .split(|character: char| character.is_whitespace() || character == '&')
                .next()
                .unwrap_or_default();
            let manifest = here.join("package.json");
            if let Ok(text) = fs::read_to_string(&manifest)
                && let Ok(package) = serde_json::from_str::<Value>(&text)
                && let Some(body) = package
                    .get("scripts")
                    .and_then(|scripts| scripts.get(script))
                    .and_then(Value::as_str)
            {
                reached.push((here.clone(), body.to_owned()));
            }
        }
        reached
    }

    /// Whether running `recipe` reaches `protoc`, through every layer it calls.
    fn reaches_protoc(body: &[String]) -> bool {
        let mut pending: Vec<(PathBuf, String)> =
            body.iter().map(|line| (root(), line.clone())).collect();
        let mut seen = BTreeSet::new();

        while let Some((directory, text)) = pending.pop() {
            if !seen.insert((directory.clone(), text.clone())) {
                continue;
            }
            for line in text.lines() {
                let line = line.trim();
                if line.starts_with('#') || line.starts_with("//") || line.contains(NOT_FOLLOWED) {
                    continue;
                }
                if line.contains("protoc ")
                    || line.contains("protoc\"")
                    || line.contains("'protoc'")
                    || line.contains("PROTOC")
                {
                    return true;
                }
                pending.extend(reached_by(line, &directory));
            }
        }
        false
    }

    fn needing_protoc() -> BTreeSet<String> {
        recipes()
            .into_iter()
            .filter(|(_name, body)| reaches_protoc(body))
            .map(|(name, _body)| name)
            .collect()
    }

    /// The recipes each job runs with `just`.
    fn recipes_of(job: &Value) -> BTreeSet<String> {
        steps_of(job)
            .iter()
            .filter_map(|step| {
                let run = text(step, "run");
                run.strip_prefix("just ")
                    .and_then(|rest| rest.split_whitespace().next())
                    .map(ToOwned::to_owned)
            })
            .collect()
    }

    fn installs_protoc(job: &Value) -> bool {
        steps_of(job)
            .iter()
            .any(|step| text(step, "run").contains("protoc.zip"))
    }

    /// Asserted before anything is derived from it: a resolution that reached no recipe would make the rule
    /// below pass over every job in the workflow.
    #[test]
    fn the_resolution_finds_the_recipes_that_run_protoc() {
        let needing = needing_protoc();

        assert!(
            needing.contains("ready-ts") && needing.contains("ready-python"),
            "the resolution did not reach `protoc` through the recipes known to run it: {needing:?}"
        );
    }

    #[test]
    fn every_job_running_a_recipe_that_needs_protoc_installs_protoc() -> Result<(), Box<dyn Error>>
    {
        let needing = needing_protoc();
        let workflow: Value = serde_saphyr::from_str(CI)?;
        let names: Vec<String> = workflow
            .get("jobs")
            .and_then(Value::as_object)
            .ok_or("the workflow has no jobs")?
            .keys()
            .cloned()
            .collect();

        let mut asked = 0_usize;
        for name in names {
            let job = job_of(&name)?;
            let wanted: BTreeSet<String> =
                recipes_of(&job).intersection(&needing).cloned().collect();
            if wanted.is_empty() {
                continue;
            }
            asked += 1;
            assert!(
                installs_protoc(&job),
                "the `{name}` job runs {wanted:?}, which reaches `protoc`, and installs none"
            );
        }

        assert!(
            asked > 0,
            "no job was found running a recipe that needs `protoc`, so this rule asked nothing"
        );
        Ok(())
    }
}

/// The `polyglot-fixtures` recipe builds the matrix fixtures of each ported SDK, and the `e2e` job runs it before
/// the cross-language cells: a runtime the fixtures need and the job does not set up is a cell that cannot start.
/// The languages are read from the scripts the recipe calls, and the runtimes from the same table the
/// conformance job is held to.
#[test]
fn the_e2e_job_sets_up_the_runtime_of_every_fixture_the_recipe_builds() -> Result<(), Box<dyn Error>>
{
    let body = JUSTFILE
        .split_once("\npolyglot-fixtures:")
        .ok_or("the justfile has no `polyglot-fixtures` recipe")?
        .1
        .lines()
        .skip(1)
        .take_while(|line| line.starts_with(' '))
        .map(str::trim)
        .collect::<Vec<_>>();
    let languages: BTreeSet<&str> = body
        .iter()
        .filter_map(|line| {
            line.strip_prefix("sdks/")?
                .split_once('/')
                .map(|(lang, _)| lang)
        })
        .collect();
    assert_eq!(
        languages,
        ["java", "python", "ts"]
            .into_iter()
            .collect::<BTreeSet<_>>(),
        "the recipe builds fixtures of other languages than expected, so the rule below asks about the wrong set"
    );

    let steps = steps_of(&job_of("e2e")?);
    for language in languages {
        let (_, action) = SETUP
            .iter()
            .find(|(name, _)| *name == language)
            .ok_or_else(|| format!("no runtime action is known for `{language}`"))?;
        assert!(
            steps
                .iter()
                .any(|step| text(step, "uses").starts_with(&format!("{action}@"))),
            "the `e2e` job runs `just polyglot-fixtures` but has no `{action}` step, so the `{language}` fixtures \
             cannot be built"
        );
    }
    Ok(())
}

/// The fixtures are built by the floor each SDK declares, so the `e2e` job must not drift from the gates.
#[test]
fn the_e2e_job_builds_the_fixtures_on_the_floors_of_the_gates() -> Result<(), Box<dyn Error>> {
    let steps = steps_of(&job_of("e2e")?);
    let version_of = |action: &str, key: &str| -> Result<String, Box<dyn Error>> {
        Ok(steps
            .iter()
            .find(|step| text(step, "uses").starts_with(&format!("{action}@")))
            .and_then(|step| step.get("with")?.get(key).map(scalar))
            .ok_or_else(|| format!("the `e2e` job has no `{action}` step pinning `{key}`"))?)
    };
    assert_eq!(version_of("actions/setup-java", "java-version")?, "21");
    assert_eq!(version_of("actions/setup-node", "node-version")?, "22.13");
    Ok(())
}
