---
description: Run an unattended orchestrated delivery to one PR (prefix the task with --yolo to widen authority)
agent: orchestrator
---

Arguments: `$ARGUMENTS`

If the arguments start with `--yolo`, the run is in **yolo** mode and the rest of the arguments are the task;
otherwise the run is in **normal** mode and all of the arguments are the task.

Load the `orchestrated-delivery` skill now and run the delivery of that task unattended, in the mode just
determined: write the mode into `.brief/STATE.md` first thing, never ask the user anything, and end in exactly
one pull request.
