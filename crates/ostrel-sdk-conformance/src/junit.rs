//! The report of a run in the `JUnit` XML format a CI system reads.

/// How one scenario ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Case {
    pub name: String,
    pub failure: Option<String>,
}

/// The report of `cases` as one suite called `suite`.
pub fn render(suite: &str, cases: &[Case]) -> String {
    let failures = cases.iter().filter(|case| case.failure.is_some()).count();
    let mut lines = vec![
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n".to_owned(),
        format!(
            "<testsuite name=\"{}\" tests=\"{}\" failures=\"{failures}\">\n",
            escaped(suite),
            cases.len()
        ),
    ];
    for case in cases {
        let (suite, name) = (escaped(suite), escaped(&case.name));
        lines.push(match &case.failure {
            None => format!("  <testcase classname=\"{suite}\" name=\"{name}\"/>\n"),
            Some(failure) => format!(
                "  <testcase classname=\"{suite}\" name=\"{name}\">\n    <failure message=\"{}\">{}</failure>\n  </testcase>\n",
                escaped(&failure.replace('\n', " ")),
                escaped(failure)
            ),
        });
    }
    lines.push("</testsuite>\n".to_owned());
    lines.concat()
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
#[path = "junit_test.rs"]
mod junit_test;
