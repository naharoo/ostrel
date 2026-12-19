use axum::http::StatusCode;
use ostrel_core::contract_diff::{BreakingEntry, RevisionDiff};
use ostrel_core::contract_listing::RevisionNumber;
use ostrel_gateway_proto::identifiers::ContractPackage;
use ostrel_registry::structural_diff::{ChangeKind, ElementKind, StructuralChange, StructuralDiff};
use serde_json::json;

use super::*;
use crate::admin_api::test_support::{
    Queries, app_over, get_json, roleless_token, scripted_read, unreachable_reads, viewer_token,
};

const PATH: &str = "/api/v1/contracts/acme.orders.v1/revisions";

type DiffQuery = (ContractPackage, RevisionNumber, RevisionNumber);

fn number(number: u32) -> RevisionNumber {
    RevisionNumber::try_from(number).unwrap()
}

pub(crate) fn diff_of(new: u32, old: u32) -> RevisionDiff {
    RevisionDiff {
        new: number(new),
        old: number(old),
        breaking: vec![BreakingEntry {
            rule: "FIELD_DELETED",
            path: "acme.orders.v1.CreateOrder.quantity".to_owned(),
            detail: "field 2 was deleted without reserving both its number and its name".to_owned(),
        }],
        structural: StructuralDiff::new(vec![
            StructuralChange {
                element: ElementKind::Field,
                name: "acme.orders.v1.CreateOrder.quantity".to_owned(),
                change: ChangeKind::Removed,
                detail: None,
            },
            StructuralChange {
                element: ElementKind::Op,
                name: "acme.orders.v1.Orders/Create".to_owned(),
                change: ChangeKind::Changed,
                detail: Some("the streaming changed from unary to server streaming".to_owned()),
            },
        ]),
    }
}

pub(crate) fn identical(revision: u32) -> RevisionDiff {
    RevisionDiff {
        new: number(revision),
        old: number(revision),
        breaking: Vec::new(),
        structural: StructuralDiff::default(),
    }
}

fn diffing(
    answer: impl Fn() -> Result<Option<RevisionDiff>, ReadError> + Send + Sync + 'static,
) -> (Router, Queries<DiffQuery>) {
    let (diff, queries) = scripted_read(answer);
    (
        app_over(AdminReads {
            diff,
            ..unreachable_reads()
        }),
        queries,
    )
}

#[tokio::test]
async fn the_diff_of_a_revision_is_against_another_and_says_which_is_which() {
    let (app, queries) = diffing(|| Ok(Some(diff_of(3, 2))));

    let (status, body) = get_json(app, &format!("{PATH}/3/diff?against=2"), &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "package": "acme.orders.v1",
            "revision": 3,
            "against": 2,
            "compatible": false,
            "breaking": [{
                "rule": "FIELD_DELETED",
                "path": "acme.orders.v1.CreateOrder.quantity",
                "detail": "field 2 was deleted without reserving both its number and its name",
            }],
            "structural": [
                {
                    "element": "field",
                    "name": "acme.orders.v1.CreateOrder.quantity",
                    "change": "removed",
                },
                {
                    "element": "op",
                    "name": "acme.orders.v1.Orders/Create",
                    "change": "changed",
                    "detail": "the streaming changed from unary to server streaming",
                },
            ],
        })
    );
    assert_eq!(
        queries.received(),
        vec![("acme.orders.v1".parse().unwrap(), number(3), number(2))]
    );
}

#[tokio::test]
async fn a_revision_against_itself_is_compatible_and_empty() {
    let (app, queries) = diffing(|| Ok(Some(identical(2))));

    let (status, body) = get_json(app, &format!("{PATH}/2/diff?against=2"), &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "package": "acme.orders.v1",
            "revision": 2,
            "against": 2,
            "compatible": true,
            "breaking": [],
            "structural": [],
        })
    );
    assert_eq!(
        queries.received(),
        vec![("acme.orders.v1".parse().unwrap(), number(2), number(2))]
    );
}

#[tokio::test]
async fn a_query_that_does_not_name_a_revision_to_compare_with_is_refused_and_nothing_is_read() {
    for (query, detail) in [
        ("", "the query needs `against`"),
        ("?against=", "the query's `against` is empty"),
        ("?against=x", "the `against` must be a revision number"),
        ("?against=0", "the `against` must be a revision number"),
        ("?against=-1", "the `against` must be a revision number"),
        ("?against=1&against=2", "the query names `against` twice"),
        ("?against=1&op=x", "the query has an unknown parameter `op`"),
        (
            "?against=1&limit=5",
            "the query has an unknown parameter `limit`",
        ),
        (
            "?against=1&cursor=a",
            "the query has an unknown parameter `cursor`",
        ),
    ] {
        let (app, queries) = diffing(|| Ok(Some(identical(1))));

        let (status, body) = get_json(app, &format!("{PATH}/3/diff{query}"), &viewer_token()).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(body["detail"], detail, "{query}");
        assert_eq!(queries.received(), Vec::new(), "{query}");
    }
}

#[tokio::test]
async fn a_revision_that_is_not_a_number_or_that_does_not_exist_is_not_found() {
    for number in ["0", "one", "-1"] {
        let (app, queries) = diffing(|| Ok(Some(identical(1))));

        let (status, body) = get_json(
            app,
            &format!("{PATH}/{number}/diff?against=1"),
            &viewer_token(),
        )
        .await;

        assert_eq!(status, StatusCode::NOT_FOUND, "{number}");
        assert_eq!(body["detail"], "no revision has this number", "{number}");
        assert_eq!(queries.received(), Vec::new(), "{number}");
    }

    let (app, _queries) = diffing(|| Ok(None));
    let (status, body) = get_json(app, &format!("{PATH}/9/diff?against=1"), &viewer_token()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["detail"], "no revision has this number");
}

#[tokio::test]
async fn a_token_that_grants_no_role_reads_nothing() {
    let (app, queries) = diffing(|| Ok(None));

    let (status, _body) =
        get_json(app, &format!("{PATH}/2/diff?against=1"), &roleless_token()).await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(queries.received(), Vec::new());
}

#[tokio::test]
async fn a_read_that_failed_answers_by_what_failed() {
    for (error, status) in [
        (
            ReadError::Unavailable("the Backend did not answer".to_owned()),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            ReadError::Internal("the revisions could not be compared".to_owned()),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
        (
            ReadError::Conflict("revision 1 does not read under this node's config".to_owned()),
            StatusCode::CONFLICT,
        ),
    ] {
        let detail = error.to_string();
        let (app, _queries) = diffing(move || Err(error.clone()));

        let (answered, body) =
            get_json(app, &format!("{PATH}/2/diff?against=1"), &viewer_token()).await;

        assert_eq!(answered, status);
        assert_eq!(body["detail"], detail);
    }
}
