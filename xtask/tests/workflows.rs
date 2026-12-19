//! What the release workflow must keep true, whoever edits it: nothing that can write to a registry, take a
//! secret or mint a token runs unless the maintainer pushed a version tag. The workflow is read as data, and every
//! rule is tested against workflows that break it before it is trusted on the real one.

use std::collections::BTreeMap;
use std::error::Error;

use serde_json::Value;

const RELEASE: &str = include_str!("../../.github/workflows/release.yml");

const PUSH_OF_A_TAG: [&str; 2] = ["github.event_name == 'push'", "github.ref_type == 'tag'"];

/// What a step may run only in a job that the push of a tag alone starts.
const WRITES: [&str; 8] = [
    ".sh publish",
    "cargo publish",
    "npm publish",
    "twine upload",
    "docker push",
    "gh release create",
    "--push",
    "gh-action-pypi-publish",
];

/// The jobs that publish, in the order a failed release is repaired in: each needs the one before.
const PUBLISHING_ORDER: [&str; 5] = ["image", "crates-io", "maven-central", "npm", "pypi"];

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

fn is_gated(job: &Value) -> bool {
    let condition = job.get("if").and_then(Value::as_str).unwrap_or_default();
    PUSH_OF_A_TAG.iter().all(|part| condition.contains(part))
}

fn steps(job: &Value) -> impl Iterator<Item = &Value> {
    job.get("steps")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn mentions_a_secret(value: &Value) -> bool {
    match value {
        Value::String(text) => text
            .split("secrets.")
            .skip(1)
            .any(|rest| !rest.starts_with("GITHUB_TOKEN")),
        Value::Array(items) => items.iter().any(mentions_a_secret),
        Value::Object(fields) => fields.values().any(mentions_a_secret),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

fn permission(job: &Value, name: &str) -> Option<String> {
    job.get("permissions")?
        .get(name)?
        .as_str()
        .map(str::to_owned)
}

fn writes_somewhere(job: &Value) -> bool {
    let grants_write = ["contents", "packages", "id-token", "deployments", "actions"]
        .iter()
        .any(|name| permission(job, name).as_deref() == Some("write"));
    job.get("environment").is_some() || grants_write || mentions_a_secret(job)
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

/// Every way the workflow lets something write to a registry, take a secret or mint a token on a run that is not
/// the push of a version tag.
fn violations(yaml: &str) -> Result<Vec<String>, Box<dyn Error>> {
    let (workflow, jobs) = jobs_of(yaml)?;
    let mut found = Vec::new();
    if workflow.get("permissions") != Some(&Value::Object(serde_json::Map::new())) {
        found.push("the workflow does not start with `permissions: {}`".to_owned());
    }
    for (name, job) in &jobs {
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
    if minting != ["pypi"] {
        found.push(format!(
            "only pypi may mint a token (id-token: write), and these do: {minting:?}"
        ));
    }
    for (before, after) in PUBLISHING_ORDER.iter().zip(PUBLISHING_ORDER.iter().skip(1)) {
        let needs = jobs
            .get(*after)
            .and_then(|job| job.get("needs"))
            .map_or_else(String::new, ToString::to_string);
        if !needs.contains(&format!("\"{before}\"")) {
            found.push(format!("{after} does not need {before}"));
        }
    }
    for name in PUBLISHING_ORDER {
        if !jobs.get(name).is_some_and(is_gated) {
            found.push(format!("{name}: is not gated on the push of a tag"));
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
  image:
    if: github.event_name == 'push' && github.ref_type == 'tag'
    permissions: { packages: write }
    steps:
      - run: scripts/release/publish-image.sh publish
  crates-io:
    if: github.event_name == 'push' && github.ref_type == 'tag'
    needs: image
    environment: release
    steps:
      - run: scripts/release/publish-crates.sh publish dir
        env: { CARGO_REGISTRY_TOKEN: '${{ secrets.CARGO_REGISTRY_TOKEN }}' }
  maven-central:
    if: github.event_name == 'push' && github.ref_type == 'tag'
    needs: crates-io
    environment: release
    steps:
      - run: scripts/release/publish-maven.sh publish dir
  npm:
    if: github.event_name == 'push' && github.ref_type == 'tag'
    needs: maven-central
    environment: release
    steps:
      - run: scripts/release/publish-npm.sh publish dir
  pypi:
    if: github.event_name == 'push' && github.ref_type == 'tag'
    needs: npm
    environment: release
    permissions: { id-token: write }
    steps:
      - uses: pypa/gh-action-pypi-publish@release/v1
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
        "      - run: scripts/release/build-crates.sh dir\n        env: { TOKEN: '${{ secrets.NPM_TOKEN }}' }",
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
            "only pypi may mint a token (id-token: write), and these do: [\"package-crates\", \"pypi\"]",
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
    let yaml = GOOD.replace("    needs: maven-central\n", "    needs: image\n");

    assert_eq!(violations(&yaml)?, ["npm does not need maven-central"]);
    Ok(())
}

/// The jobs that carry a release out; each runs on every push of a version tag, whatever changed since the last one.
const RELEASING: [&str; 7] = [
    "image",
    "crates-io",
    "maven-central",
    "npm",
    "pypi",
    "release",
    "published",
];

const THE_TAG: &str = "github.event_name == 'push' && github.ref_type == 'tag'";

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
        if job.get("if").and_then(Value::as_str) != Some(THE_TAG) {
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
  image: { if: &tag "github.event_name == 'push' && github.ref_type == 'tag'", steps: [{ run: a }] }
  crates-io: { if: *tag, steps: [{ run: a }] }
  maven-central: { if: *tag, steps: [{ run: a }] }
  npm: { if: *tag, steps: [{ run: a }] }
  pypi:
    if: *tag
    steps:
      - run: a
      - if: steps.decision.outputs.skip != 'true'
        uses: x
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
