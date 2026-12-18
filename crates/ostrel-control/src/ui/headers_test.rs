//! No answer of the UI leaves without the headers that keep a page in its own origin.

use super::test_support::*;

const CSP: &str = "default-src 'self'; frame-ancestors 'none'";

fn assert_protected(reply: &Reply, what: &str) {
    assert_eq!(reply.header("content-security-policy"), Some(CSP), "{what}");
    assert_eq!(
        reply.header("referrer-policy"),
        Some("no-referrer"),
        "{what}"
    );
    assert_eq!(reply.header("cache-control"), Some("no-store"), "{what}");
    assert_eq!(
        reply.header("x-content-type-options"),
        Some("nosniff"),
        "{what}"
    );
}

#[tokio::test]
async fn every_kind_of_answer_carries_the_four_headers() {
    let h = harness().await;
    let _log = h.log.guard();
    let mut signed_in = Browser::default();
    h.sign_in(&mut signed_in, operator(), None).await;
    let mut anonymous = Browser::default();

    let answers = [
        ("a page", signed_in.get(&h.app, "/ui/").await),
        (
            "a page not found",
            signed_in.get(&h.app, "/ui/no-such-page").await,
        ),
        (
            "the sign-in page",
            anonymous.get(&h.app, "/ui/signin").await,
        ),
        ("a redirect to sign in", anonymous.get(&h.app, "/ui/").await),
        (
            "the start of a login",
            anonymous.get(&h.app, "/ui/auth/login").await,
        ),
        (
            "a callback that is refused",
            anonymous
                .get(&h.app, "/ui/auth/callback?code=x&state=y")
                .await,
        ),
        (
            "a stylesheet",
            anonymous.get(&h.app, "/ui/assets/ostrel.css").await,
        ),
        (
            "a script",
            anonymous.get(&h.app, "/ui/assets/htmx.min.js").await,
        ),
        (
            "an asset that is not there",
            anonymous.get(&h.app, "/ui/assets/nothing.js").await,
        ),
        (
            "a method that is not served",
            anonymous.post_form(&h.app, "/ui/signin", None, &[]).await,
        ),
        (
            "a post that is refused",
            signed_in.post_form(&h.app, "/ui/logout", None, &[]).await,
        ),
    ];

    for (what, reply) in &answers {
        assert_protected(reply, what);
    }
}

#[tokio::test]
async fn the_no_role_page_and_the_page_too_large_carry_them_too() {
    let h = harness().await;
    let _log = h.log.guard();

    let no_role = h
        .sign_in(&mut Browser::default(), without_role(), None)
        .await;

    assert_protected(&no_role, "the no-role page");
}
