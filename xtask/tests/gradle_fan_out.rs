//! How many Gradle builds one pull-request event starts, counted from the workflows themselves.
//!
//! The builds resolve the same artefacts from the same repositories at once, and a repository that answers one of
//! them with a refusal fails a job for a reason outside the build. A mirror of those repositories is the fix that
//! removes the cause and lies outside this repository; what this repository can hold is the fan-out, so that a job
//! added to either workflow is a decision and not an accident. `needs:` cannot order jobs of different workflows,
//! so both workflows are read.
//!
//! A job runs Gradle when it sets up a JDK. Each cell of its matrix is a build, unless the setup step is held to
//! one leg. Nothing here reads a clock, a port or the network: the workflows are compiled in as text.

use std::collections::BTreeMap;
use std::error::Error;

use serde_json::Value;

const CI: &str = include_str!("../../.github/workflows/ci.yml");
const RELEASE: &str = include_str!("../../.github/workflows/release.yml");

const JDK_SETUP: &str = "actions/setup-java@";
const GRADLE_SETUP: &str = "gradle/actions/setup-gradle@";

/// The builds one pull-request event starts, by job, and the reason each is allowed. A job added to a workflow
/// that sets up a JDK fails the test below until it is listed here, which is the moment to ask whether it must be
/// a separate build.
const BUILDS: [(&str, usize); 5] = [
    ("ci/e2e", 3),
    ("ci/example-tests-java", 1),
    ("ci/ready-java", 1),
    ("ci/sdk-conformance", 1),
    ("release/package-maven", 1),
];

type Builds = BTreeMap<String, usize>;

fn parse(yaml: &str) -> Result<Value, Box<dyn Error>> {
    Ok(serde_saphyr::from_str(yaml)?)
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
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

/// Whether the workflow starts on a pull request at all.
fn runs_on_pull_requests(workflow: &Value) -> bool {
    workflow
        .get("on")
        .is_some_and(|on| on.get("pull_request").is_some())
}

/// A job with no condition starts on every event; one with a condition starts on a pull request only when the
/// condition does not name another event.
fn starts_on_a_pull_request(job: &Value) -> bool {
    let condition = text(job, "if");
    condition.is_empty()
        || !condition.contains("github.event_name")
        || condition.contains("pull_request")
}

/// The cells of the matrix, which a step held to one leg by `matrix.<key> == '<value>'` narrows to that leg.
fn builds_of(job: &Value, setup: &Value) -> usize {
    if text(setup, "if").starts_with("matrix.") {
        return 1;
    }
    job.get("strategy")
        .and_then(|strategy| strategy.get("matrix"))
        .and_then(Value::as_object)
        .map_or(1, |matrix| {
            matrix
                .iter()
                .filter(|(key, _)| !matches!(key.as_str(), "include" | "exclude"))
                .filter_map(|(_, values)| values.as_array().map(Vec::len))
                .product()
        })
}

fn builds_started_by(name: &str, yaml: &str) -> Result<Builds, Box<dyn Error>> {
    let workflow = parse(yaml)?;
    if !runs_on_pull_requests(&workflow) {
        return Ok(Builds::new());
    }
    Ok(jobs(&workflow)
        .into_iter()
        .filter(|(_, job)| starts_on_a_pull_request(job))
        .filter_map(|(id, job)| {
            let setup = steps(job)
                .into_iter()
                .find(|step| text(step, "uses").starts_with(JDK_SETUP))?;
            Some((format!("{name}/{id}"), builds_of(job, setup)))
        })
        .collect())
}

fn builds_of_both(ci: &str, release: &str) -> Result<Builds, Box<dyn Error>> {
    let mut builds = builds_started_by("ci", ci)?;
    builds.extend(builds_started_by("release", release)?);
    Ok(builds)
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
fn the_pull_request_event_starts_the_pinned_gradle_builds_and_no_more() -> Result<(), Box<dyn Error>>
{
    let found = builds_of_both(CI, RELEASE)?;

    assert!(
        !found.is_empty(),
        "no Gradle job was found in either workflow, so the count below asks about nothing"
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

#[test]
fn a_gradle_job_added_to_either_workflow_is_reported_by_name() -> Result<(), Box<dyn Error>> {
    let extra = "
  fourth-gradle-job:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/setup-java@v6
";
    for (workflow, ci, release) in [
        ("ci", format!("{CI}{extra}"), RELEASE.to_owned()),
        ("release", CI.to_owned(), format!("{RELEASE}{extra}")),
    ] {
        let found = builds_of_both(&ci, &release)?;
        assert_eq!(
            differences(&found, &pinned()),
            vec![format!(
                "`{workflow}/fourth-gradle-job` is a new Gradle job, starting 1 build(s) of one pull-request event"
            )]
        );
    }
    Ok(())
}

#[test]
fn a_matrix_that_grows_is_reported_for_the_builds_it_adds() -> Result<(), Box<dyn Error>> {
    let wider = CI.replacen("shard: [1, 2, 3]", "shard: [1, 2, 3, 4]", 1);
    assert_ne!(wider, CI, "the e2e matrix is not the one the test widens");

    assert_eq!(
        differences(&builds_of_both(&wider, RELEASE)?, &pinned()),
        vec!["`ci/e2e` starts 4 Gradle builds and 3 are pinned".to_owned()]
    );
    Ok(())
}

#[test]
fn a_job_that_stops_running_gradle_leaves_a_stale_pin() -> Result<(), Box<dyn Error>> {
    let without = CI.replacen(
        "uses: actions/setup-java@v6",
        "uses: actions/setup-node@v7",
        1,
    );
    let found = builds_of_both(&without, RELEASE)?;

    assert_eq!(differences(&found, &pinned()).len(), 1);
    Ok(())
}

#[test]
fn a_job_only_a_tag_or_a_dispatch_starts_is_not_a_build_of_a_pull_request()
-> Result<(), Box<dyn Error>> {
    let extra = "
  tag-only:
    if: github.event_name == 'push' && github.ref_type == 'tag'
    steps:
      - uses: actions/setup-java@v6
";
    let found = builds_of_both(CI, &format!("{RELEASE}{extra}"))?;

    assert_eq!(differences(&found, &pinned()), Vec::<String>::new());
    Ok(())
}

/// Every Gradle job restores the dependencies of the last run and not nothing: `setup-gradle` restores the most
/// recent entry of the same job when no entry is exact, and then of any job on the same runner, where the
/// `cache: gradle` of `setup-java` restores only the entry its key names exactly and so starts cold on the run
/// that changes a version. The two must not both manage the Gradle home.
fn violations(name: &str, yaml: &str) -> Result<Vec<String>, Box<dyn Error>> {
    let workflow = parse(yaml)?;
    let mut found = Vec::new();
    for (id, job) in jobs(&workflow) {
        let steps = steps(job);
        let Some((jdk, jdk_step)) = steps
            .iter()
            .enumerate()
            .find(|(_, step)| text(step, "uses").starts_with(JDK_SETUP))
        else {
            continue;
        };
        if !starts_on_a_pull_request(job) {
            continue;
        }
        let job_name = format!("{name}/{id}");
        let Some((gradle, gradle_step)) = steps
            .iter()
            .enumerate()
            .find(|(_, step)| text(step, "uses").starts_with(GRADLE_SETUP))
        else {
            found.push(format!(
                "`{job_name}` runs Gradle and has no `setup-gradle` step"
            ));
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
        if jdk_step
            .get("with")
            .and_then(|with| with.get("cache"))
            .is_some()
        {
            found.push(format!(
                "`{job_name}` caches the Gradle home twice: `setup-java` has a `cache`"
            ));
        }
        let with = gradle_step.get("with");
        for (key, forbidden) in [
            ("cache-provider", "basic"),
            ("cache-provider", "external"),
            ("cache-disabled", "true"),
            ("cache-write-only", "true"),
            ("gradle-home-cache-strict-match", "true"),
        ] {
            let value = with.and_then(|with| with.get(key)).map(|value| {
                value
                    .as_str()
                    .map_or_else(|| value.to_string(), ToOwned::to_owned)
            });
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
fn every_gradle_job_restores_the_gradle_home_by_restore_keys() -> Result<(), Box<dyn Error>> {
    let mut found = violations("ci", CI)?;
    found.extend(violations("release", RELEASE)?);

    assert_eq!(found, Vec::<String>::new());
    Ok(())
}

#[test]
fn a_gradle_job_that_caches_by_setup_java_or_without_setup_gradle_is_reported()
-> Result<(), Box<dyn Error>> {
    let bare = "
  bare:
    steps:
      - uses: actions/setup-java@v6
        with:
          cache: gradle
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
    let early = "
  early:
    steps:
      - uses: actions/setup-java@v6
      - run: ./gradlew --version
      - uses: gradle/actions/setup-gradle@v6
";

    assert_eq!(
        violations("ci", &format!("jobs:{bare}"))?,
        vec!["`ci/bare` runs Gradle and has no `setup-gradle` step".to_owned(),]
    );
    assert_eq!(
        violations("ci", &format!("jobs:{with_both}"))?,
        vec![
            "`ci/both` caches the Gradle home twice: `setup-java` has a `cache`".to_owned(),
            "`ci/both` sets `cache-provider: basic`, which gives up the restore keys".to_owned(),
        ]
    );
    assert_eq!(
        violations("ci", &format!("jobs:{early}"))?,
        vec!["`ci/early` runs a command between the JDK and `setup-gradle`, before the cache is restored".to_owned()]
    );
    Ok(())
}
