//! A command's answer in the output the user asked for.

use serde_json::Value;

use super::args::Output;
use super::table::{self, Column};
use super::yaml;
use crate::terminal;

/// How the `table` output lays an answer out.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Layout {
    /// An array of items, a line each.
    Rows(&'static [Column]),
    /// One object, a line per member.
    Detail,
    /// A document printed as it was served.
    Document,
}

/// `value` as `output` writes it. `json` and `yaml` are the answer whatever the layout.
pub(crate) fn render(output: Output, layout: &Layout, value: &Value) -> String {
    match output {
        Output::Json => format!("{}\n", terminal::json_text(value, true)),
        Output::Yaml => yaml::document(value),
        Output::Table => match layout {
            Layout::Rows(columns) => {
                table::rows(columns, value.as_array().map_or(&[], Vec::as_slice))
            }
            Layout::Detail => table::detail(value),
            Layout::Document => format!("{}\n", terminal::json_text(value, false)),
        },
    }
}

#[cfg(test)]
#[path = "render_test.rs"]
mod render_test;
