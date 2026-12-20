//! What the release workflow must keep true, whoever edits it: nothing that can write to a registry, take a
//! secret or mint a token runs unless the maintainer pushed a version tag. The workflow is read as data, and every
//! rule is tested against workflows that break it before it is trusted on the real one.

use std::collections::BTreeMap;
use std::error::Error;

use serde_json::Value;

const RELEASE: &str = include_str!("../../.github/workflows/release.yml");

/// The only condition under which a job may hold a secret, an environment or a write: compared as a whole after
/// the braces and the spacing of the expression are dropped, so that `a || b` and `a && b || true` are not it.
const THE_TAG: &str = "github.event_name == 'push' && github.ref_type == 'tag'";

/// What a step may run only in a job that the push of a tag alone starts.
const WRITES: [&str; 11] = [
    ".sh publish",
    ".sh validate",
    "cargo publish",
    "npm publish",
    "twine upload",
    "docker push",
    "gh release create",
    "--push",
    "gh-action-pypi-publish",
    "build-push-action",
    "docker/login-action",
];

/// The jobs that publish, in the order a failed release is repaired in: each needs the one before.
const PUBLISHING_ORDER: [&str; 5] = ["image", "pypi", "npm", "crates-io", "maven-central"];

/// The jobs that hold the secrets or the permissions of a release, each of which asks the reviewer of the
/// environment `release` for a click.
const IN_THE_ENVIRONMENT: [&str; 7] = [
    "preflight",
    "maven-validate",
    "image",
    "pypi",
    "npm",
    "crates-io",
    "maven-central",
];

/// The jobs that mint a token: `PyPI`, npm and `crates.io` take the OIDC token of the job and nothing else, and the
/// preflight offers it to the last two without publishing.
const MINTING: [&str; 4] = ["crates-io", "npm", "preflight", "pypi"];

/// The only secrets a release names, all of Maven Central: it has no trusted publishing. The other registries
/// have it, and a stored token of theirs would be a fallback that works unseen.
const SECRETS_OF_A_RELEASE: [&str; 4] = [
    "CENTRAL_PORTAL_USERNAME",
    "CENTRAL_PORTAL_PASSWORD",
    "MAVEN_SIGNING_KEY",
    "MAVEN_SIGNING_PASSWORD",
];

/// What a release checks and uploads before it publishes anything: the image needs both.
const BEFORE_ANYTHING_PUBLISHES: [&str; 2] = ["preflight", "maven-validate"];

type Jobs = BTreeMap<String, Value>;

fn jobs_of(yaml: &str) -> Result<(Value, Jobs), Box<dyn Error>> {
    let workflow: Value = serde_saphyr::from_str(yaml)?;
    let jobs = workflow
        .get("jobs")
        .and_then(Value::as_object)
        .ok_or("the workflow has no jobs")?
        .iter()
        .map(|(name, job)| (name.clone(), job.clone()))
        .collect();
    Ok((workflow, jobs))
}

fn the_condition_of(job: &Value) -> String {
    let condition = job.get("if").and_then(Value::as_str).unwrap_or_default();
    condition
        .replace("${{", " ")
        .replace("}}", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_gated(job: &Value) -> bool {
    the_condition_of(job) == THE_TAG
}

fn steps(job: &Value) -> impl Iterator<Item = &Value> {
    job.get("steps")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn is_identifier_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_'
}

/// Whether the text names the `secrets` context in any way (`secrets.X`, `secrets['X']`, `toJSON(secrets)`, a
/// `secrets:` key) other than the token of the workflow itself. GitHub reads context names without regard to
/// case, so `SECRETS.X` is the same thing.
fn names_a_secret(text: &str) -> bool {
    let lowered = text.to_ascii_lowercase();
    lowered.match_indices("secrets").any(|(start, word)| {
        let before = lowered
            .get(..start)
            .and_then(|head| head.chars().next_back());
        let rest = lowered.get(start + word.len()..).unwrap_or_default();
        let is_a_word = !before.is_some_and(is_identifier_character)
            && !rest.chars().next().is_some_and(is_identifier_character);
        let is_the_token = rest
            .strip_prefix(".github_token")
            .is_some_and(|after| !after.chars().next().is_some_and(is_identifier_character));
        is_a_word && !is_the_token
    })
}

fn mentions_a_secret(value: &Value) -> bool {
    match value {
        Value::String(text) => names_a_secret(text),
        Value::Array(items) => items.iter().any(mentions_a_secret),
        Value::Object(fields) => fields
            .iter()
            .any(|(key, field)| names_a_secret(key) || mentions_a_secret(field)),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

/// A permission given as one word (`write-all`, `read-all`) cannot be read scope by scope, so it counts as a
/// grant; so does `write` for a scope of any name.
fn grants_a_write(permissions: Option<&Value>) -> bool {
    match permissions {
        Some(Value::String(_)) => true,
        Some(Value::Object(scopes)) => scopes.values().any(|level| level == "write"),
        Some(Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_)) | None => false,
    }
}

fn permission(job: &Value, name: &str) -> Option<String> {
    job.get("permissions")?
        .get(name)?
        .as_str()
        .map(str::to_owned)
}

fn writes_somewhere(job: &Value) -> bool {
    job.get("environment").is_some()
        || grants_a_write(job.get("permissions"))
        || mentions_a_secret(job)
}

fn runs_a_write(job: &Value) -> Option<String> {
    steps(job).find_map(|step| {
        let run = step.get("run").and_then(Value::as_str).unwrap_or_default();
        let uses = step.get("uses").and_then(Value::as_str).unwrap_or_default();
        WRITES
            .iter()
            .find(|write| run.contains(**write) || uses.contains(**write))
            .map(|write| (*write).to_owned())
    })
}

/// What holds of every workflow of the repository: nothing that holds an environment, a secret or a write
/// permission, or runs a write, is anything but a job the push of a version tag alone starts; the workflow
/// itself names no secret and grants no write; no job calls a workflow this test cannot read; and the jobs
/// named in `may_mint` are the only ones that mint a token.
fn violations_of_any_workflow_that_may_mint(
    yaml: &str,
    may_mint: &[&str],
) -> Result<Vec<String>, Box<dyn Error>> {
    let (workflow, jobs) = jobs_of(yaml)?;
    let mut found = Vec::new();
    if workflow.get("permissions").is_none() {
        found.push(
            "the workflow sets no top-level `permissions`, so its jobs get the repository's default token permissions"
                .to_owned(),
        );
    }
    if grants_a_write(workflow.get("permissions")) {
        found.push("the workflow grants a write permission at its top".to_owned());
    }
    let outside_the_jobs = workflow.as_object().map(|fields| {
        fields
            .iter()
            .filter(|(key, _)| key.as_str() != "jobs")
            .any(|(key, field)| names_a_secret(key) || mentions_a_secret(field))
    });
    if outside_the_jobs == Some(true) {
        found.push("the workflow names a secret outside its jobs".to_owned());
    }
    for (name, job) in &jobs {
        if job.get("uses").is_some() {
            found.push(format!("{name}: calls a workflow the test cannot read"));
        }
        if is_gated(job) {
            continue;
        }
        if writes_somewhere(job) {
            found.push(format!(
                "{name}: holds an environment, a write permission or a secret and is not gated on the push of a tag"
            ));
        }
        if let Some(write) = runs_a_write(job) {
            found.push(format!(
                "{name}: runs `{write}` and is not gated on the push of a tag"
            ));
        }
    }
    let minting: Vec<_> = jobs
        .iter()
        .filter(|(_, job)| permission(job, "id-token").as_deref() == Some("write"))
        .map(|(name, _)| name.as_str())
        .collect();
    if minting != may_mint {
        found.push(format!(
            "only {may_mint:?} may mint a token (id-token: write), and these do: {minting:?}"
        ));
    }
    Ok(found)
}

fn violations_of_any_workflow(yaml: &str) -> Result<Vec<String>, Box<dyn Error>> {
    violations_of_any_workflow_that_may_mint(yaml, &[])
}

fn needs_of(jobs: &Jobs, name: &str) -> String {
    jobs.get(name)
        .and_then(|job| job.get("needs"))
        .map_or_else(String::new, ToString::to_string)
}

/// The names after `secrets.` in the text, in capitals, in order, the token of the workflow aside.
fn secrets_named(text: &str) -> Vec<String> {
    let lowered = text.to_ascii_lowercase();
    lowered
        .split("secrets.")
        .skip(1)
        .map(|rest| {
            rest.chars()
                .take_while(|character| is_identifier_character(*character))
                .collect::<String>()
                .to_ascii_uppercase()
        })
        .filter(|name| name != "GITHUB_TOKEN")
        .collect()
}

/// Every way the release workflow lets something write to a registry, take a secret or mint a token on a run that
/// is not the push of a version tag, and every way it lets a publication happen out of order or unreviewed.
fn violations(yaml: &str) -> Result<Vec<String>, Box<dyn Error>> {
    let (workflow, jobs) = jobs_of(yaml)?;
    let mut found = Vec::new();
    if workflow.get("permissions") != Some(&Value::Object(serde_json::Map::new())) {
        found.push("the workflow does not start with `permissions: {}`".to_owned());
    }
    found.extend(violations_of_any_workflow_that_may_mint(yaml, &MINTING)?);
    for name in secrets_named(yaml) {
        if !SECRETS_OF_A_RELEASE.contains(&name.as_str()) {
            found.push(format!(
                "the workflow names the secret {name}, and a release holds only those of Maven Central"
            ));
        }
    }
    for (before, after) in PUBLISHING_ORDER.iter().zip(PUBLISHING_ORDER.iter().skip(1)) {
        if !needs_of(&jobs, after).contains(&format!("\"{before}\"")) {
            found.push(format!("{after} does not need {before}"));
        }
    }
    for before in BEFORE_ANYTHING_PUBLISHES {
        if !needs_of(&jobs, "image").contains(&format!("\"{before}\"")) {
            found.push(format!("image does not need {before}"));
        }
    }
    if !needs_of(&jobs, "maven-validate").contains("\"preflight\"") {
        found.push("maven-validate does not need preflight".to_owned());
    }
    for name in IN_THE_ENVIRONMENT {
        let job = jobs.get(name);
        if !job.is_some_and(is_gated) {
            found.push(format!("{name}: is not gated on the push of a tag"));
        }
        if job
            .and_then(|job| job.get("environment"))
            .and_then(Value::as_str)
            != Some("release")
        {
            found.push(format!("{name}: does not run in the environment `release`"));
        }
    }
    Ok(found)
}

#[test]
fn the_release_workflow_lets_nothing_write_unless_a_version_tag_is_pushed()
-> Result<(), Box<dyn Error>> {
    assert_eq!(violations(RELEASE)?, Vec::<String>::new());
    Ok(())
}

#[test]
fn the_release_workflow_can_be_run_by_hand() {
    assert!(RELEASE.contains("\n  workflow_dispatch:"));
}

const GOOD: &str = r"
permissions: {}
jobs:
  preflight:
    if: github.event_name == 'push' && github.ref_type == 'tag'
    environment: release
    permissions: { contents: read, id-token: write }
    steps:
      - run: scripts/release/preflight.sh check
        env: { CENTRAL_PASSWORD: '${{ secrets.CENTRAL_PORTAL_PASSWORD }}' }
  maven-validate:
    if: github.event_name == 'push' && github.ref_type == 'tag'
    needs: preflight
    environment: release
    steps:
      - run: scripts/release/publish-maven.sh validate dir
        env: { OSTREL_SIGNING_KEY: '${{ secrets.MAVEN_SIGNING_KEY }}' }
  image:
    if: github.event_name == 'push' && github.ref_type == 'tag'
    needs: [preflight, maven-validate]
    environment: release
    permissions: { packages: write }
    steps:
      - run: scripts/release/publish-image.sh publish
  pypi:
    if: github.event_name == 'push' && github.ref_type == 'tag'
    needs: image
    environment: release
    permissions: { id-token: write }
    steps:
      - uses: pypa/gh-action-pypi-publish@0123456789abcdef0123456789abcdef01234567
  npm:
    if: github.event_name == 'push' && github.ref_type == 'tag'
    needs: pypi
    environment: release
    permissions: { id-token: write }
    steps:
      - run: scripts/release/publish-npm.sh publish dir
  crates-io:
    if: github.event_name == 'push' && github.ref_type == 'tag'
    needs: npm
    environment: release
    permissions: { id-token: write }
    steps:
      - id: auth
        uses: rust-lang/crates-io-auth-action@0123456789abcdef0123456789abcdef01234567
      - run: scripts/release/publish-crates.sh publish dir
        env: { CARGO_REGISTRY_TOKEN: '${{ steps.auth.outputs.token }}' }
  maven-central:
    if: github.event_name == 'push' && github.ref_type == 'tag'
    needs: crates-io
    environment: release
    steps:
      - run: scripts/release/publish-maven.sh publish dir
        env: { CENTRAL_PASSWORD: '${{ secrets.CENTRAL_PORTAL_PASSWORD }}' }
  package-crates:
    permissions: { contents: read }
    steps:
      - run: scripts/release/build-crates.sh dir
";

#[test]
fn a_workflow_that_gates_every_write_has_no_violation() -> Result<(), Box<dyn Error>> {
    assert_eq!(violations(GOOD)?, Vec::<String>::new());
    Ok(())
}

fn without_the_gate_of(job: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in GOOD.lines() {
        if line.starts_with("  ") && !line.starts_with("   ") {
            inside = line.trim_end() == format!("  {job}:");
        }
        if inside && line.trim_start().starts_with("if:") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

#[test]
fn a_publishing_job_that_loses_its_gate_is_reported_for_its_environment_and_its_writes()
-> Result<(), Box<dyn Error>> {
    assert_eq!(
        violations(&without_the_gate_of("npm"))?,
        [
            "npm: holds an environment, a write permission or a secret and is not gated on the push of a tag",
            "npm: runs `.sh publish` and is not gated on the push of a tag",
            "npm: is not gated on the push of a tag",
        ]
    );
    Ok(())
}

#[test]
fn a_gate_that_a_tag_alone_would_pass_is_not_a_gate() -> Result<(), Box<dyn Error>> {
    let yaml = GOOD.replace(
        "  npm:\n    if: github.event_name == 'push' && github.ref_type == 'tag'",
        "  npm:\n    if: github.ref_type == 'tag'",
    );

    assert_eq!(
        violations(&yaml)?,
        [
            "npm: holds an environment, a write permission or a secret and is not gated on the push of a tag",
            "npm: runs `.sh publish` and is not gated on the push of a tag",
            "npm: is not gated on the push of a tag",
        ]
    );
    Ok(())
}

#[test]
fn a_dry_run_job_that_takes_a_secret_is_reported() -> Result<(), Box<dyn Error>> {
    let yaml = GOOD.replace(
        "      - run: scripts/release/build-crates.sh dir",
        "      - run: scripts/release/build-crates.sh dir\n        env: { TOKEN: '${{ secrets.MAVEN_SIGNING_KEY }}' }",
    );

    assert_eq!(
        violations(&yaml)?,
        [
            "package-crates: holds an environment, a write permission or a secret and is not gated on the push of a tag"
        ]
    );
    Ok(())
}

#[test]
fn the_token_of_the_workflow_is_not_a_secret_of_the_environment() -> Result<(), Box<dyn Error>> {
    let yaml = GOOD.replace(
        "      - run: scripts/release/build-crates.sh dir",
        "      - run: scripts/release/build-crates.sh dir\n        env: { GH_TOKEN: '${{ secrets.GITHUB_TOKEN }}' }",
    );

    assert_eq!(violations(&yaml)?, Vec::<String>::new());
    Ok(())
}

#[test]
fn a_dry_run_job_that_publishes_by_a_command_of_a_tool_is_reported() -> Result<(), Box<dyn Error>> {
    for (command, write) in [
        ("cargo publish --dry-run", "cargo publish"),
        ("npm publish", "npm publish"),
        ("twine upload dist/*", "twine upload"),
        ("docker buildx build --push .", "--push"),
        ("gh release create v1", "gh release create"),
    ] {
        let yaml = GOOD.replace(
            "      - run: scripts/release/build-crates.sh dir",
            &format!("      - run: {command}"),
        );

        assert_eq!(
            violations(&yaml)?,
            [format!(
                "package-crates: runs `{write}` and is not gated on the push of a tag"
            )],
            "{command}"
        );
    }
    Ok(())
}

#[test]
fn a_job_other_than_pypi_that_mints_a_token_is_reported() -> Result<(), Box<dyn Error>> {
    let yaml = GOOD.replace(
        "    permissions: { contents: read }\n    steps:\n      - run: scripts/release/build-crates.sh dir",
        "    permissions: { id-token: write }\n    steps:\n      - run: scripts/release/build-crates.sh dir",
    );

    assert_eq!(
        violations(&yaml)?,
        [
            "package-crates: holds an environment, a write permission or a secret and is not gated on the push of a tag",
            "only [\"crates-io\", \"npm\", \"preflight\", \"pypi\"] may mint a token (id-token: write), and these do: [\"crates-io\", \"npm\", \"package-crates\", \"preflight\", \"pypi\"]",
        ]
    );
    Ok(())
}

#[test]
fn a_workflow_whose_permissions_are_not_empty_is_reported() -> Result<(), Box<dyn Error>> {
    let yaml = GOOD.replacen("permissions: {}", "permissions: { contents: read }", 1);

    assert_eq!(
        violations(&yaml)?,
        ["the workflow does not start with `permissions: {}`"]
    );
    Ok(())
}

#[test]
fn registries_are_published_to_in_a_fixed_order() -> Result<(), Box<dyn Error>> {
    let yaml = GOOD.replace("    needs: pypi\n", "    needs: image\n");

    assert_eq!(violations(&yaml)?, ["npm does not need pypi"]);
    Ok(())
}

/// The jobs that carry a release out; each runs on every push of a version tag, whatever changed since the last one.
const RELEASING: [&str; 9] = [
    "preflight",
    "maven-validate",
    "image",
    "pypi",
    "npm",
    "crates-io",
    "maven-central",
    "release",
    "published",
];

/// The one step that may be conditional in a releasing job: the one that skips a rerun of a version a registry
/// already holds with the very same files.
const THE_REPEAT_OF_A_PUBLICATION: &str = "steps.decision.outputs.skip != 'true'";

/// Everything in the workflow that would let one target be released without the others: a release is of the whole
/// repository at one version, so no trigger filters by path or takes an input, no releasing job has a condition
/// beyond the tag, and nothing continues past a failure or skips an upload of files a registry already holds.
fn release_model_violations(yaml: &str) -> Result<Vec<String>, Box<dyn Error>> {
    let (workflow, jobs) = jobs_of(yaml)?;
    let mut found = Vec::new();
    let triggers = workflow.get("on");
    for trigger in ["push", "pull_request"] {
        let filtered = triggers
            .and_then(|on| on.get(trigger))
            .is_some_and(|value| {
                value.get("paths").is_some() || value.get("paths-ignore").is_some()
            });
        if filtered {
            found.push(format!("{trigger} filters by path"));
        }
    }
    if triggers
        .and_then(|on| on.get("workflow_dispatch"))
        .is_some_and(|value| value.get("inputs").is_some())
    {
        found.push("workflow_dispatch takes an input".to_owned());
    }
    for (name, job) in &jobs {
        if job.get("continue-on-error").is_some() {
            found.push(format!("{name}: continues on error"));
        }
        for step in steps(job) {
            if step.get("continue-on-error").is_some() {
                found.push(format!("{name}: a step continues on error"));
            }
            let skips_existing = step
                .get("with")
                .is_some_and(|with| with.get("skip-existing").is_some());
            if skips_existing {
                found.push(format!(
                    "{name}: a step skips files the registry already holds"
                ));
            }
        }
    }
    for name in RELEASING {
        let Some(job) = jobs.get(name) else {
            found.push(format!("{name}: is not a job of the workflow"));
            continue;
        };
        if the_condition_of(job) != THE_TAG {
            found.push(format!(
                "{name}: runs on more than the push of a tag, or on less"
            ));
        }
        let conditional = steps(job)
            .filter_map(|step| step.get("if").and_then(Value::as_str))
            .any(|condition| condition != THE_REPEAT_OF_A_PUBLICATION);
        if conditional {
            found.push(format!("{name}: a step can be skipped"));
        }
    }
    Ok(found)
}

#[test]
fn the_release_workflow_releases_every_target_at_every_tag() -> Result<(), Box<dyn Error>> {
    assert_eq!(release_model_violations(RELEASE)?, Vec::<String>::new());
    Ok(())
}

const WHOLE: &str = r#"
on:
  push: { tags: ['v*'] }
  pull_request:
  workflow_dispatch:
jobs:
  preflight: { if: &tag "github.event_name == 'push' && github.ref_type == 'tag'", steps: [{ run: a }] }
  maven-validate: { if: *tag, steps: [{ run: a }] }
  image: { if: *tag, steps: [{ run: a }] }
  pypi:
    if: *tag
    steps:
      - run: a
      - if: steps.decision.outputs.skip != 'true'
        uses: x
  npm: { if: *tag, steps: [{ run: a }] }
  crates-io: { if: *tag, steps: [{ run: a }] }
  maven-central: { if: *tag, steps: [{ run: a }] }
  release: { if: *tag, steps: [{ run: a }] }
  published: { if: *tag, steps: [{ run: a }] }
"#;

fn broken(from: &str, to: &str) -> String {
    assert!(WHOLE.contains(from), "{from}");
    WHOLE.replacen(from, to, 1)
}

#[test]
fn a_workflow_that_releases_everything_at_every_tag_has_no_violation() -> Result<(), Box<dyn Error>>
{
    assert_eq!(release_model_violations(WHOLE)?, Vec::<String>::new());
    Ok(())
}

#[test]
fn a_trigger_that_filters_by_path_is_reported() -> Result<(), Box<dyn Error>> {
    let yaml = broken(
        "push: { tags: ['v*'] }",
        "push: { tags: ['v*'], paths: ['sdks/**'] }",
    );

    assert_eq!(release_model_violations(&yaml)?, ["push filters by path"]);
    Ok(())
}

#[test]
fn a_run_by_hand_that_takes_an_input_is_reported() -> Result<(), Box<dyn Error>> {
    let yaml = broken(
        "  workflow_dispatch:\n",
        "  workflow_dispatch:\n    inputs: { only: { type: string } }\n",
    );

    assert_eq!(
        release_model_violations(&yaml)?,
        ["workflow_dispatch takes an input"]
    );
    Ok(())
}

#[test]
fn a_releasing_job_with_a_condition_beyond_the_tag_is_reported() -> Result<(), Box<dyn Error>> {
    let yaml = broken(
        "npm: { if: *tag,",
        "npm: { if: \"github.event_name == 'push' && github.ref_type == 'tag' && needs.x.outputs.changed == 'true'\",",
    );

    assert_eq!(
        release_model_violations(&yaml)?,
        ["npm: runs on more than the push of a tag, or on less"]
    );
    Ok(())
}

#[test]
fn a_releasing_step_that_can_be_skipped_is_reported() -> Result<(), Box<dyn Error>> {
    let yaml = broken(
        "crates-io: { if: *tag, steps: [{ run: a }] }",
        "crates-io: { if: *tag, steps: [{ run: a, if: \"needs.x.outputs.changed\" }] }",
    );

    assert_eq!(
        release_model_violations(&yaml)?,
        ["crates-io: a step can be skipped"]
    );
    Ok(())
}

#[test]
fn an_upload_that_skips_files_the_registry_holds_is_reported() -> Result<(), Box<dyn Error>> {
    let yaml = broken(
        "        uses: x\n",
        "        uses: x\n        with: { skip-existing: true }\n",
    );

    assert_eq!(
        release_model_violations(&yaml)?,
        ["pypi: a step skips files the registry already holds"]
    );
    Ok(())
}

#[test]
fn a_job_or_step_that_continues_past_a_failure_is_reported() -> Result<(), Box<dyn Error>> {
    let yaml = broken(
        "npm: { if: *tag,",
        "npm: { continue-on-error: true, if: *tag,",
    );
    assert_eq!(
        release_model_violations(&yaml)?,
        ["npm: continues on error"]
    );

    let yaml = broken(
        "maven-central: { if: *tag, steps: [{ run: a }] }",
        "maven-central: { if: *tag, steps: [{ run: a, continue-on-error: true }] }",
    );
    assert_eq!(
        release_model_violations(&yaml)?,
        ["maven-central: a step continues on error"]
    );
    Ok(())
}

#[test]
fn a_release_without_one_of_its_jobs_is_reported() -> Result<(), Box<dyn Error>> {
    let yaml = broken("  published: { if: *tag, steps: [{ run: a }] }\n", "");

    assert_eq!(
        release_model_violations(&yaml)?,
        ["published: is not a job of the workflow"]
    );
    Ok(())
}

const UNGATED_JOB_HOLDS_A_PRIVILEGE: &str = "package-crates: holds an environment, a write permission or a secret and is not gated on the push of a tag";

fn in_the_dry_run_job(extra: &str) -> String {
    GOOD.replace(
        "      - run: scripts/release/build-crates.sh dir",
        &format!("      - run: scripts/release/build-crates.sh dir\n{extra}"),
    )
}

#[test]
fn a_gate_that_ors_the_push_with_the_tag_is_not_a_gate() -> Result<(), Box<dyn Error>> {
    for condition in [
        "github.event_name == 'push' || github.ref_type == 'tag'",
        "github.event_name == 'push' && github.ref_type == 'tag' || true",
        "github.event_name == 'push' && github.ref_type == 'tag' || always()",
        "!cancelled() && github.event_name == 'push' && github.ref_type == 'tag'",
    ] {
        let yaml = GOOD.replace(
            "  npm:\n    if: github.event_name == 'push' && github.ref_type == 'tag'",
            &format!("  npm:\n    if: \"{condition}\""),
        );

        assert_eq!(
            violations(&yaml)?,
            [
                "npm: holds an environment, a write permission or a secret and is not gated on the push of a tag",
                "npm: runs `.sh publish` and is not gated on the push of a tag",
                "npm: is not gated on the push of a tag",
            ],
            "{condition}"
        );
    }
    Ok(())
}

#[test]
fn a_gate_written_with_the_expression_braces_and_other_spacing_is_still_the_gate()
-> Result<(), Box<dyn Error>> {
    let yaml = GOOD.replace(
        "  npm:\n    if: github.event_name == 'push' && github.ref_type == 'tag'",
        "  npm:\n    if: ${{  github.event_name == 'push'   &&  github.ref_type == 'tag' }}",
    );

    assert_eq!(violations(&yaml)?, Vec::<String>::new());
    Ok(())
}

#[test]
fn permissions_given_as_one_word_are_reported() -> Result<(), Box<dyn Error>> {
    for word in ["write-all", "read-all"] {
        let yaml = GOOD.replace(
            "  package-crates:\n    permissions: { contents: read }",
            &format!("  package-crates:\n    permissions: {word}"),
        );

        assert_eq!(
            violations(&yaml)?,
            [UNGATED_JOB_HOLDS_A_PRIVILEGE],
            "{word}"
        );
    }
    Ok(())
}

#[test]
fn a_write_scope_of_any_name_is_reported() -> Result<(), Box<dyn Error>> {
    for scope in [
        "attestations",
        "pull-requests",
        "issues",
        "statuses",
        "checks",
        "pages",
        "security-events",
        "discussions",
    ] {
        let yaml = GOOD.replace(
            "  package-crates:\n    permissions: { contents: read }",
            &format!("  package-crates:\n    permissions: {{ contents: read, {scope}: write }}"),
        );

        assert_eq!(
            violations(&yaml)?,
            [UNGATED_JOB_HOLDS_A_PRIVILEGE],
            "{scope}"
        );
    }
    Ok(())
}

#[test]
fn a_secret_named_in_a_way_other_than_a_dotted_name_is_reported() -> Result<(), Box<dyn Error>> {
    for reference in [
        "${{ secrets['MAVEN_SIGNING_KEY'] }}",
        "${{ secrets[ 'MAVEN_SIGNING_KEY' ] }}",
        "${{ toJSON(secrets) }}",
        "${{ format('{0}', secrets) }}",
        "${{ secrets.MAVEN_SIGNING_KEY }}",
    ] {
        let yaml = in_the_dry_run_job(&format!("        env: {{ T: \"{reference}\" }}"));

        assert_eq!(
            violations(&yaml)?,
            [UNGATED_JOB_HOLDS_A_PRIVILEGE],
            "{reference}"
        );
    }
    Ok(())
}

#[test]
fn a_secret_named_at_the_top_of_the_workflow_is_reported() -> Result<(), Box<dyn Error>> {
    let yaml = GOOD.replace(
        "permissions: {}\n",
        "permissions: {}\nenv:\n  T: ${{ secrets.MAVEN_SIGNING_KEY }}\n",
    );

    assert_eq!(
        violations(&yaml)?,
        ["the workflow names a secret outside its jobs"]
    );
    Ok(())
}

#[test]
fn a_job_that_calls_a_workflow_is_reported_with_or_without_inherited_secrets()
-> Result<(), Box<dyn Error>> {
    let called = GOOD.replace(
        "  package-crates:\n    permissions: { contents: read }\n    steps:\n      - run: scripts/release/build-crates.sh dir\n",
        "  package-crates:\n    uses: ./.github/workflows/other.yml\n",
    );
    assert_eq!(
        violations(&called)?,
        ["package-crates: calls a workflow the test cannot read"]
    );

    let inherited = called.replace(
        "    uses: ./.github/workflows/other.yml\n",
        "    uses: ./.github/workflows/other.yml\n    secrets: inherit\n",
    );
    assert_eq!(
        violations(&inherited)?,
        [
            "package-crates: calls a workflow the test cannot read",
            UNGATED_JOB_HOLDS_A_PRIVILEGE,
        ]
    );
    Ok(())
}

#[test]
fn a_build_push_action_is_a_write() -> Result<(), Box<dyn Error>> {
    let yaml = in_the_dry_run_job(
        "      - uses: docker/build-push-action@v6\n        with: { push: true }",
    );

    assert_eq!(
        violations(&yaml)?,
        ["package-crates: runs `build-push-action` and is not gated on the push of a tag"]
    );
    Ok(())
}

#[test]
fn every_workflow_of_the_repository_keeps_the_rules() -> Result<(), Box<dyn Error>> {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.github/workflows");
    let mut checked = Vec::new();
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        if path.extension().is_some_and(|extension| extension == "yml") {
            let name = path
                .file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
            let yaml = std::fs::read_to_string(&path)?;
            let found = if name == "release.yml" {
                violations(&yaml)?
            } else {
                violations_of_any_workflow(&yaml)?
            };
            assert_eq!(found, Vec::<String>::new(), "{name}");
            checked.push(name);
        }
    }
    assert!(
        checked.contains(&"release.yml".to_owned()) && checked.contains(&"ci.yml".to_owned()),
        "{checked:?}"
    );
    Ok(())
}

#[test]
fn an_image_that_does_not_wait_for_the_checks_before_it_is_reported() -> Result<(), Box<dyn Error>>
{
    let yaml = GOOD.replace(
        "    needs: [preflight, maven-validate]\n",
        "    needs: [preflight]\n",
    );
    assert_eq!(violations(&yaml)?, ["image does not need maven-validate"]);

    let yaml = GOOD.replace(
        "    needs: [preflight, maven-validate]\n",
        "    needs: [maven-validate]\n",
    );
    assert_eq!(violations(&yaml)?, ["image does not need preflight"]);

    let yaml = GOOD.replace("    needs: preflight\n", "    needs: []\n");
    assert_eq!(
        violations(&yaml)?,
        ["maven-validate does not need preflight"]
    );
    Ok(())
}

#[test]
fn a_publishing_job_outside_the_release_environment_is_reported() -> Result<(), Box<dyn Error>> {
    for job in IN_THE_ENVIRONMENT {
        let from = format!("  {job}:\n");
        let at = GOOD.find(&from).ok_or("job not in GOOD")?;
        let rest = GOOD.get(at..).ok_or("bad slice")?;
        let without = rest.replacen("    environment: release\n", "", 1);
        let yaml = format!("{}{without}", GOOD.get(..at).ok_or("bad slice")?);

        let found = violations(&yaml)?;

        assert!(
            found.contains(&format!("{job}: does not run in the environment `release`")),
            "{job}: {found:?}"
        );
    }
    Ok(())
}

#[test]
fn a_stored_token_of_a_registry_with_trusted_publishing_is_reported() -> Result<(), Box<dyn Error>>
{
    for secret in ["CARGO_REGISTRY_TOKEN", "NPM_TOKEN"] {
        let yaml = GOOD.replace(
            "      - run: scripts/release/publish-npm.sh publish dir",
            &format!(
                "      - run: scripts/release/publish-npm.sh publish dir\n        env: {{ T: '${{{{ secrets.{secret} }}}}' }}"
            ),
        );

        assert_eq!(
            violations(&yaml)?,
            [format!(
                "the workflow names the secret {secret}, and a release holds only those of Maven Central"
            )]
        );
    }
    Ok(())
}

#[test]
fn the_token_of_the_crates_action_is_not_a_secret_and_a_job_that_mints_without_the_action_is_reported()
-> Result<(), Box<dyn Error>> {
    let yaml = GOOD.replace(
        "    permissions: { id-token: write }\n    steps:\n      - id: auth",
        "    permissions: { contents: read }\n    steps:\n      - id: auth",
    );

    assert_eq!(
        violations(&yaml)?,
        [
            "only [\"crates-io\", \"npm\", \"preflight\", \"pypi\"] may mint a token (id-token: write), and these do: [\"npm\", \"preflight\", \"pypi\"]"
        ]
    );
    Ok(())
}

#[test]
fn the_secrets_context_is_matched_whatever_the_case() -> Result<(), Box<dyn Error>> {
    for reference in [
        "${{ SECRETS.MAVEN_SIGNING_KEY }}",
        "${{ Secrets['MAVEN_SIGNING_KEY'] }}",
        "${{ toJSON(Secrets) }}",
        "${{ toJSON(SECRETS) }}",
    ] {
        let yaml = in_the_dry_run_job(&format!("        env: {{ T: \"{reference}\" }}"));

        assert_eq!(
            violations(&yaml)?,
            [UNGATED_JOB_HOLDS_A_PRIVILEGE],
            "{reference}"
        );
    }
    Ok(())
}

#[test]
fn a_secret_of_a_registry_with_trusted_publishing_is_reported_whatever_the_case()
-> Result<(), Box<dyn Error>> {
    let yaml = GOOD.replace(
        "      - run: scripts/release/publish-npm.sh publish dir",
        "      - run: scripts/release/publish-npm.sh publish dir\n        env: { T: '${{ SECRETS.NPM_TOKEN }}' }",
    );

    assert_eq!(
        violations(&yaml)?,
        [
            "the workflow names the secret NPM_TOKEN, and a release holds only those of Maven Central"
        ]
    );
    Ok(())
}

#[test]
fn the_token_of_the_workflow_is_not_a_secret_whatever_the_case() -> Result<(), Box<dyn Error>> {
    let yaml = in_the_dry_run_job("        env: { T: '${{ Secrets.github_token }}' }");

    assert_eq!(violations(&yaml)?, Vec::<String>::new());
    Ok(())
}

#[test]
fn a_workflow_without_top_level_permissions_is_reported() -> Result<(), Box<dyn Error>> {
    let yaml = "jobs:\n  a:\n    permissions: { contents: read }\n    steps:\n      - run: true\n";

    assert_eq!(
        violations_of_any_workflow(yaml)?,
        [
            "the workflow sets no top-level `permissions`, so its jobs get the repository's default token permissions"
        ]
    );
    let yaml = yaml.replace("jobs:", "permissions: read-all\njobs:");
    assert_eq!(
        violations_of_any_workflow(&yaml)?,
        ["the workflow grants a write permission at its top"]
    );
    let yaml = GOOD.replacen("permissions: {}\n", "", 1);
    assert!(
        violations_of_any_workflow_that_may_mint(&yaml, &MINTING)?.contains(
            &"the workflow sets no top-level `permissions`, so its jobs get the repository's default token permissions"
                .to_owned()
        )
    );
    Ok(())
}

/// Which step of a job, by position, first satisfies the predicate.
fn position_of(job: &Value, wanted: impl Fn(&Value) -> bool) -> Option<usize> {
    steps(job).position(wanted)
}

fn runs(step: &Value, command: &str) -> bool {
    step.get("run")
        .and_then(Value::as_str)
        .is_some_and(|run| run.contains(command))
}

fn uploads(step: &Value) -> bool {
    step.get("uses")
        .and_then(Value::as_str)
        .is_some_and(|uses| uses.starts_with("actions/upload-artifact@"))
}

/// What a package job runs after the build that the hash-pinned tools made: it seals the files the registry will
/// receive before any step that runs code nobody pinned.
fn unsealed_package_job(yaml: &str, name: &str, unpinned: &str) -> Result<bool, Box<dyn Error>> {
    let (_, jobs) = jobs_of(yaml)?;
    let job = jobs.get(name).ok_or("no such job")?;
    let upload = position_of(job, uploads).ok_or("the job uploads nothing")?;
    let install =
        position_of(job, |step| runs(step, unpinned)).ok_or("the job installs nothing")?;
    Ok(install < upload)
}

#[test]
fn the_files_pypi_receives_are_uploaded_before_any_unpinned_code_runs() -> Result<(), Box<dyn Error>>
{
    assert!(!unsealed_package_job(
        RELEASE,
        "package-python",
        "install-python.sh"
    )?);
    Ok(())
}

#[test]
fn a_package_job_that_installs_before_it_uploads_is_reported() -> Result<(), Box<dyn Error>> {
    let yaml = "jobs:\n  p:\n    steps:\n      - run: scripts/release/install-python.sh d\n      - uses: actions/upload-artifact@v7\n";

    assert!(unsealed_package_job(yaml, "p", "install-python.sh")?);
    Ok(())
}

/// `PyPI` refuses a file it already holds, and the upload sends a whole directory, so a release whose wheel is
/// public and whose sdist is not can only be completed by sending the directory the decision staged: the files
/// `PyPI` does not hold yet.
#[test]
fn pypi_is_sent_only_the_files_the_decision_staged() -> Result<(), Box<dyn Error>> {
    let (_, jobs) = jobs_of(RELEASE)?;
    let job = jobs.get("pypi").ok_or("no pypi job")?;
    let directory = steps(job)
        .filter(|step| {
            step.get("uses")
                .and_then(Value::as_str)
                .is_some_and(|uses| uses.contains("gh-action-pypi-publish"))
        })
        .filter_map(|step| step.get("with")?.get("packages-dir")?.as_str())
        .next()
        .ok_or("the pypi job uploads no directory")?;

    assert!(
        directory.contains("steps.decision.outputs.packages-dir"),
        "{directory}"
    );
    Ok(())
}

#[test]
fn the_npm_cli_of_the_publishing_job_is_an_exact_version_installed_without_scripts()
-> Result<(), Box<dyn Error>> {
    let (_, jobs) = jobs_of(RELEASE)?;
    let job = jobs.get("npm").ok_or("no npm job")?;
    let install = steps(job)
        .filter_map(|step| step.get("run").and_then(Value::as_str))
        .find(|run| run.contains("npm install"))
        .ok_or("no npm install")?;
    let (_, spec) = install.split_once("npm@").ok_or("no npm@")?;
    let version = spec.split_whitespace().next().unwrap_or_default();

    assert!(
        version.split('.').count() == 3
            && version.split('.').all(|part| part.parse::<u32>().is_ok()),
        "{install}"
    );
    assert!(install.contains("--ignore-scripts"), "{install}");
    Ok(())
}
