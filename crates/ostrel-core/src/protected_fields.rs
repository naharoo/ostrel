//! Every field of every record the Backend stores that the spec calls user data, and how each is kept from an
//! adapter in the clear. The scenarios that drive a use case with encryption on report what an adapter was handed
//! for each field they own, and this checks it, so a field that reaches an adapter unsealed fails a test, and a
//! field no scenario observes does too.

use ostrel_crypto::Purpose;

/// Which use case writes the field to the Backend, and so which scenario observes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Via {
    Admission,
    Completion,
    Stream,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keeping {
    /// Sealed by the use case, as a scenario proves.
    Sealed(Via),
    /// Still handed to an adapter in the clear; the work that seals it is named here and must remove the row.
    #[expect(
        dead_code,
        reason = "a field a later stage seals starts here, and the enumeration test lists it until it does"
    )]
    Deferred { until: &'static str },
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Field {
    pub(crate) name: &'static str,
    /// How the spec's list of stored user data names it; none for a field that list names with another.
    pub(crate) spec_term: Option<&'static str>,
    pub(crate) purposes: &'static [Purpose],
    pub(crate) keeping: Keeping,
}

pub(crate) const FIELDS: [Field; 10] = [
    Field {
        name: "request",
        spec_term: Some("Request payloads"),
        purposes: &[Purpose::Request],
        keeping: Keeping::Sealed(Via::Admission),
    },
    Field {
        name: "result",
        spec_term: Some("results"),
        purposes: &[Purpose::Result],
        keeping: Keeping::Sealed(Via::Completion),
    },
    Field {
        name: "cached dedup result",
        spec_term: Some("cached dedup results/errors"),
        purposes: &[Purpose::Result],
        keeping: Keeping::Sealed(Via::Completion),
    },
    Field {
        name: "cached dedup error",
        spec_term: None,
        purposes: &[Purpose::AppError],
        keeping: Keeping::Sealed(Via::Completion),
    },
    Field {
        name: "stream item",
        spec_term: Some("stream items"),
        purposes: &[Purpose::ItemUp, Purpose::ItemDown],
        keeping: Keeping::Sealed(Via::Stream),
    },
    Field {
        name: "app error payload",
        spec_term: Some("app error payloads"),
        purposes: &[Purpose::AppError],
        keeping: Keeping::Sealed(Via::Completion),
    },
    Field {
        name: "custom metadata",
        spec_term: Some("custom metadata"),
        purposes: &[Purpose::Metadata],
        keeping: Keeping::Sealed(Via::Admission),
    },
    Field {
        name: "forward blob",
        spec_term: Some("forwarded identity blobs"),
        purposes: &[Purpose::Forward],
        keeping: Keeping::Sealed(Via::Admission),
    },
    Field {
        name: "forwarded token",
        spec_term: Some("forwarded raw tokens"),
        purposes: &[Purpose::Token],
        keeping: Keeping::Sealed(Via::Admission),
    },
    Field {
        name: "span user attributes",
        spec_term: None,
        purposes: &[Purpose::UserAttributes],
        keeping: Keeping::Sealed(Via::Admission),
    },
];

/// What a scenario saw of one field: the bytes the field holds in the clear (from a run with no seal, which the
/// field's name must be found in) and every byte an adapter was handed in a run with encryption on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Observed {
    pub(crate) field: &'static str,
    pub(crate) plain: Vec<u8>,
    pub(crate) unsealed_run: Vec<u8>,
    pub(crate) sealed_run: Vec<u8>,
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

/// The fields the scenario of `via` must observe.
pub(crate) fn sealed_by(via: Via) -> Vec<&'static str> {
    FIELDS
        .iter()
        .filter(|field| field.keeping == Keeping::Sealed(via))
        .map(|field| field.name)
        .collect()
}

/// The fields still handed to an adapter in the clear, with what removes each row.
pub(crate) fn deferred() -> Vec<(&'static str, &'static str)> {
    FIELDS
        .iter()
        .filter_map(|field| match field.keeping {
            Keeping::Deferred { until } => Some((field.name, until)),
            Keeping::Sealed(_) => None,
        })
        .collect()
}

/// What is wrong with what a scenario of `via` observed, one line each; nothing when every field it owns was
/// observed, was visible in the clear to an adapter without a seal, and was not with one.
pub(crate) fn findings(via: Via, observed: &[Observed]) -> Vec<String> {
    let mut found = Vec::new();
    let mut expected = sealed_by(via);
    expected.sort_unstable();
    let mut seen: Vec<&str> = observed.iter().map(|one| one.field).collect();
    seen.sort_unstable();
    if seen != expected {
        found.push(format!(
            "observed {seen:?} where {expected:?} are sealed by {via:?}"
        ));
    }
    for one in observed {
        if !contains(&one.unsealed_run, &one.plain) {
            found.push(format!(
                "{}: the marker is not in what an adapter is handed without a seal, so the scenario proves nothing",
                one.field
            ));
        }
        if contains(&one.sealed_run, &one.plain) {
            found.push(format!(
                "{}: reached an adapter unsealed with encryption on",
                one.field
            ));
        }
    }
    found
}

#[cfg(test)]
#[path = "protected_fields_test.rs"]
mod protected_fields_test;
