# 0608. The call page lists attempts, the rail's search is a link, and the bars are text until the stage that reviews the pages against the reference

- Status: Accepted. Amended by [0747](0747-the-call-page-draws-its-attempts-on-a-time-axis-of-svg-shapes.md)
- Date: 2026-12-17

## Context

The reference draws the attempts on a time axis with inline `--l` and `--w` styles and the palette as a dialog with a fixed list, and the Content-Security-Policy of decision 18 forbids an inline style.

## Decision

The call page lists each attempt as the reference's `timeline` does, without the axis above it; the topline's search is a link to the calls list, where an id can be filtered; the free credits per group are text, not bars. Each of these is the reference's look reached without an inline style, and the stage that reviews the built pages beside the reference decides whether a stepped class or an SVG gives the axis back.

## Consequences

The pages differ from the reference in these three places, which the review stage lists for the maintainer.
