# 0560. The tag check of a release refuses only a tag the registry says exists, and a package that does not exist yet is free

- Status: Accepted. Amends [0541](0541-the-release-workflow-refuses-a-tag-that-is-not-on-master-an-image-that-fails-its-test-and-a-version-already-published-and-marks-a-pre-release-tag.md)
- Date: 2026-12-16

## Context

[0541](0541-the-release-workflow-refuses-a-tag-that-is-not-on-master-an-image-that-fails-its-test-and-a-version-already-published-and-marks-a-pre-release-tag.md) has `scripts/require-free-image-tag.sh` ask `docker buildx imagetools inspect` about the reference and call it free only where the answer says `not found`, `NAME_UNKNOWN` or `MANIFEST_UNKNOWN`. It said so itself: a first push to a package that does not exist yet may be answered otherwise, and the first release would fail until the script learned that wording. The workflow has never run, and the first release is the one that must work. The last review of the fix rounds asked for the risk to be removed, not admitted.

## Decision

The script asks the registry the same way and reads the answer so that only a positive one refuses:

- the inspect succeeds: the tag exists, and the script fails with "already published";
- the answer says `not found`, `NAME_UNKNOWN` or `MANIFEST_UNKNOWN` (the reference or its package is unknown), or `denied` or `unauthorized` (what the token service of a registry answers to the read of a manifest in a package that does not exist yet, and the one case that is its first release): the tag is free;
- any other answer, such as a failed lookup, a timeout or a server error, fails, loudly, with the answer, because it does not tell.

The words are matched without regard to case. The workflow's job holds `packages: write` and logs in before the check, so a package that exists is readable by it and is answered with its manifests or `not found`; the residual risk of reading `denied` as free is a package that exists and that the job's token cannot read, which the push that follows would then fail on. That failure is loud and publishes nothing, and no digest is replaced. The workflow is unchanged.

Each branch was seen with a stand-in `docker` that answers with a chosen status and text (exists, `not found`, `NAME_UNKNOWN`, `MANIFEST_UNKNOWN`, `denied`, `unauthorized`, a failed lookup, a 503), and each pattern was seen to fail its case when removed. `denied` and `unauthorized` failed before the change.

## Consequences

The first release no longer depends on a registry's wording for an unpublished package. An answer that is none of these still stops a release rather than being guessed. `shellcheck` passes on the script. The stand-in runs are by hand, as 0541 says of the scripts; the workflow is still checked by `actionlint` and has not run.
