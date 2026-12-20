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
