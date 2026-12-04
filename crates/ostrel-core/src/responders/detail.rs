//! The sanitisation of the human-readable detail a responder reports with a result.

/// The longest detail a result may carry to a caller, in bytes.
pub const MAX_DETAIL_BYTES: usize = 1024;

/// `detail` as a caller may see it: every control character removed, then the rest cut to
/// [`MAX_DETAIL_BYTES`] without splitting a character. A responder's stack trace never survives, because the
/// line breaks that hold it together are control characters.
pub fn sanitized_detail(detail: &str) -> String {
    let mut sanitized: String = detail.chars().filter(|text| !text.is_control()).collect();
    let fits = sanitized
        .char_indices()
        .map(|(index, _)| index)
        .chain([sanitized.len()])
        .take_while(|index| *index <= MAX_DETAIL_BYTES)
        .last()
        .unwrap_or_default();
    sanitized.truncate(fits);
    sanitized
}

#[cfg(test)]
#[path = "detail_test.rs"]
mod detail_test;
