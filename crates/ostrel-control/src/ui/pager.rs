//! Next and Previous under a list. The Admin API's cursors run forward only, so Previous returns through the
//! cursors of the pages already visited, which the query string keeps.

use super::form::encode;

/// The links under a page of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Pager {
    pub(super) previous: Option<String>,
    pub(super) next: Option<String>,
}

fn link(path: &str, filters: &[(&str, &str)], cursor: Option<(&str, &str)>) -> String {
    let mut query: Vec<String> = filters
        .iter()
        .map(|(name, value)| format!("{name}={}", encode(value)))
        .collect();
    if let Some((cursor, prev)) = cursor {
        query.push(format!("cursor={}", encode(cursor)));
        query.push(format!("prev={}", encode(prev)));
    }
    if query.is_empty() {
        path.to_owned()
    } else {
        format!("{path}?{}", query.join("&"))
    }
}

impl Pager {
    /// The links of the page `query` asked for, whose answer continues at `next`.
    pub(super) fn of(query: &[(String, String)], next: Option<&str>, path: &str) -> Self {
        let filters: Vec<(&str, &str)> = query
            .iter()
            .filter(|(name, _)| name != "cursor" && name != "prev")
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        let value = |name: &str| {
            query
                .iter()
                .find(|(candidate, _)| candidate == name)
                .map_or("", |(_, value)| value.as_str())
        };
        let (cursor, prev) = (value("cursor"), value("prev"));
        let visited: Vec<&str> = prev.split(',').filter(|part| !part.is_empty()).collect();
        let previous = (!cursor.is_empty()).then(|| match visited.split_last() {
            None => link(path, &filters, None),
            Some((last, rest)) => link(path, &filters, Some((last, &rest.join(",")))),
        });
        let next = next.map(|next| {
            let mut seen = visited.clone();
            if !cursor.is_empty() {
                seen.push(cursor);
            }
            link(path, &filters, Some((next, &seen.join(","))))
        });
        Self { previous, next }
    }
}

#[cfg(test)]
#[path = "pager_test.rs"]
mod pager_test;
