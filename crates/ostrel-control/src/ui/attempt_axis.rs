//! The attempts of a branch on a time axis, as the bars of an inline SVG: positions are attributes of the
//! shapes, never a style, which the Content-Security-Policy forbids.

use super::view::J;

/// One attempt as a bar of the axis, in hundredths of a percent of its width written as `12.34`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AttemptBar {
    pub(super) tone: String,
    pub(super) x: String,
    pub(super) width: String,
    pub(super) y: usize,
    pub(super) title: String,
}

/// The bars of the attempts of a branch, and where now stands among them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AttemptAxis {
    pub(super) bars: Vec<AttemptBar>,
    pub(super) now: Option<String>,
    pub(super) height: usize,
}

impl J {
    pub(super) fn attempt_axis(&self, _call: &Self, _terminal: bool) -> AttemptAxis {
        AttemptAxis {
            bars: Vec::new(),
            now: None,
            height: 0,
        }
    }
}

#[cfg(test)]
#[path = "attempt_axis_test.rs"]
mod attempt_axis_test;
