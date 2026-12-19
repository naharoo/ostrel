//! The attempts of a branch on a time axis, as the bars of an inline SVG: positions are attributes of the
//! shapes, never a style, which the Content-Security-Policy forbids.

use super::view::{J, span_text};

/// One attempt as a bar of the axis, in hundredths of a percent of its width written as `12.34`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AttemptBar {
    pub(super) tone: String,
    pub(super) x: String,
    pub(super) width: String,
    pub(super) y: usize,
    pub(super) height: usize,
    pub(super) title: String,
}

/// The bars of the attempts of a branch, and where now stands among them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AttemptAxis {
    pub(super) bars: Vec<AttemptBar>,
    pub(super) now: Option<String>,
    pub(super) height: usize,
}

const FULL: i128 = 10_000;
/// The narrowest a bar is drawn, so an attempt of no duration is still seen.
const NARROWEST: i128 = 50;
const ROW: usize = 14;
const GAP: usize = 4;

/// `hundredths` of a percent as `12.34`.
fn percent(hundredths: i128) -> String {
    format!("{}.{:02}", hundredths / 100, hundredths % 100)
}

impl J {
    /// The attempts of this branch on an axis from the admission of `call` to its deadline, or, where the call
    /// is `terminal`, to the end of its last attempt; a call still running past its deadline is drawn to now. On a
    /// terminal call an attempt that has no end is drawn to the end of the last one that has, never to now.
    pub(super) fn attempt_axis(&self, call: &Self, terminal: bool) -> AttemptAxis {
        let attempts = self.list("attempts");
        let now = self.now_us();
        let start = i128::from(call.n("admittedAtUnixUs"));
        let latest_end = attempts
            .iter()
            .filter(|attempt| attempt.has("endedAtUnixUs"))
            .map(|attempt| i128::from(attempt.n("endedAtUnixUs")))
            .max();
        let ends_at = |attempt: &Self| -> i128 {
            let claimed = i128::from(attempt.n("claimedAtUnixUs"));
            if attempt.has("endedAtUnixUs") {
                i128::from(attempt.n("endedAtUnixUs"))
            } else if terminal {
                latest_end.unwrap_or(claimed).max(claimed)
            } else {
                i128::from(now)
            }
        };
        let end = if terminal {
            attempts.iter().map(ends_at).max().unwrap_or(start)
        } else {
            i128::from(call.n("deadlineUnixUs")).max(i128::from(now))
        };
        let span = (end - start).max(1);
        let at = |instant: i128| ((instant - start) * FULL / span).clamp(0, FULL);
        let bars: Vec<AttemptBar> = attempts
            .iter()
            .enumerate()
            .map(|(row, attempt)| {
                let ended = ends_at(attempt);
                let claimed = i128::from(attempt.n("claimedAtUnixUs"));
                let left = at(claimed).min(FULL - NARROWEST);
                let width = (at(ended) - left).max(NARROWEST);
                AttemptBar {
                    tone: attempt.axis_tone(),
                    x: percent(left),
                    width: percent(width),
                    y: row * (ROW + GAP),
                    height: ROW,
                    title: attempt.axis_title(ended - claimed),
                }
            })
            .collect();
        AttemptAxis {
            height: bars.len() * (ROW + GAP),
            now: (!terminal).then(|| percent(at(i128::from(now)))),
            bars,
        }
    }

    /// How the bar of the attempt is drawn: the tone of its outcome's badge, or `live` while it runs.
    fn axis_tone(&self) -> String {
        if !self.has("outcome") {
            return "live".to_owned();
        }
        let tone = self.at("outcome").tone("code");
        tone.strip_prefix("oc-").unwrap_or(tone).to_owned()
    }

    fn axis_title(&self, took: i128) -> String {
        let took = span_text(i64::try_from(took.max(0)).unwrap_or(i64::MAX));
        let number = self.n("attempt");
        if self.has("outcome") {
            format!(
                "Attempt {number}: {} after {took}",
                self.at("outcome").s("code")
            )
        } else {
            format!("Attempt {number}: running for {took}")
        }
    }
}

#[cfg(test)]
#[path = "attempt_axis_test.rs"]
mod attempt_axis_test;
