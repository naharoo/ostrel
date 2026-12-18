# 0747. The call page draws its attempts on a time axis of SVG shapes

- Status: Accepted. Amends [0608](0608-the-call-page-lists-attempts-the-rail-s-search-is-a-link-and-the-bars-are-text-until-the-stage-that-reviews-th.md)
- Date: 2026-12-18

## Context

The reference draws the attempts of a call as bars on a time axis, positioned by inline `--l` and `--w` styles, which the Content-Security-Policy forbids. [ADR 0608](0608-the-call-page-lists-attempts-the-rail-s-search-is-a-link-and-the-bars-are-text-until-the-stage-that-reviews-th.md) listed the attempts and left to the review stage whether a stepped class or an SVG gives the axis back.

## Decision

An inline `<svg>` draws the axis. The position of a shape is an attribute of the shape (`x`, `y`, `width`, `height`, `viewBox`), and a presentation attribute is no style: the page carries no `style` attribute, which a page test states. The colour of a bar is a class of the stylesheet (`axis-ok`, `axis-warn`, `axis-bad`, `axis-neutral`, `axis-unknown`, `axis-live`: the tone of the attempt's outcome badge, or `live` while it runs; each has a rule of the stylesheet, which a test states, `neutral` and `unknown` drawing in the muted colour of a bar with no outcome to colour).

`AttemptAxis` (`ostrel-control/src/ui/attempt_axis.rs`) is the one place the geometry is decided, in integer hundredths of a percent so that no float is formatted: the axis runs from the admission of the call to its deadline, to now where a running call overran the deadline, or to the end of its last attempt where the call is over (an attempt with no end on a finished call is drawn to the end of the last attempt that has one, never to now); an attempt is a bar from its claim to its end (to now while it runs), cut to the axis, never narrower than half a percent, one row each. A running call marks now with a dashed line. Each bar has a `<title>` naming its attempt, how it ended and how long it took, and the list of attempts stays under the axis as the accessible text of the same data: the axis is an `img` that says so.

## Consequences

The page departs from the reference in what the SVG cannot do with a stretched viewBox: the `#n` text inside each bar and the tick labels. The review index lists it. A branch with no attempt draws no axis.
