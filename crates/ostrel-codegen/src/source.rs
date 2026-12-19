//! The text of a generated file as it is written: lines at a depth, with no whitespace on a blank one.

/// A file under construction, written line by line at the depth the writer stands at.
#[derive(Debug)]
pub(crate) struct Source {
    unit: &'static str,
    depth: usize,
    lines: Vec<String>,
}

impl Source {
    pub(crate) fn new(unit: &'static str) -> Self {
        Self {
            unit,
            depth: 0,
            lines: Vec::new(),
        }
    }

    pub(crate) fn line(&mut self, text: impl AsRef<str>) {
        let text = text.as_ref();
        if text.is_empty() {
            self.lines.push(String::new());
        } else {
            self.lines
                .push(format!("{}{text}", self.unit.repeat(self.depth)));
        }
    }

    pub(crate) fn blank(&mut self) {
        self.line("");
    }

    pub(crate) fn indent(&mut self) {
        self.depth += 1;
    }

    pub(crate) fn dedent(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    /// `head`, the lines `body` writes one level deeper, then `tail` unless it is empty.
    pub(crate) fn block(&mut self, head: &str, tail: &str, body: impl FnOnce(&mut Self)) {
        self.line(head);
        self.indent();
        body(self);
        self.dedent();
        if !tail.is_empty() {
            self.line(tail);
        }
    }

    pub(crate) fn finish(self) -> String {
        let mut text = self.lines.join("\n");
        text.push('\n');
        text
    }
}

#[cfg(test)]
#[path = "source_test.rs"]
mod source_test;
