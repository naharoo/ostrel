//! The UI of a node of a cluster in Firefox, behind TLS: a person signs in through the fake issuer, the session
//! cookie is the `__Host-` one and the browser keeps it over https, and the pages that differ by role are
//! photographed in both themes for each role.

use crate::m7_ui::{WAIT, screens};
use crate::support::Test;
use crate::ui_rig::{Rig, SESSION_COOKIE};

#[tokio::test(flavor = "multi_thread")]
async fn the_session_cookie_of_a_node_behind_tls_is_the_host_cookie_and_the_browser_keeps_it()
-> Test {
    let rig = Rig::start("").await?;

    rig.sign_in_as("operator").await?;

    let cookies = rig.browser.cookies().await?;
    let session = cookies
        .iter()
        .find(|cookie| cookie["name"] == SESSION_COOKIE)
        .unwrap_or_else(|| panic!("the browser keeps {SESSION_COOKIE}: {cookies:?}"));
    assert_eq!(session["secure"], true);
    assert_eq!(session["httpOnly"], true);
    assert_eq!(session["path"], "/");
    assert_eq!(session["sameSite"], "Lax");
    assert_eq!(
        rig.browser
            .run("return document.cookie;", Vec::new())
            .await?,
        "",
        "a script cannot read the session cookie"
    );
    rig.browser.goto(&format!("{}/ui/calls", rig.base)).await?;
    rig.browser
        .until_true(
            "the calls page signed in",
            WAIT,
            "return location.pathname === '/ui/calls' && !!document.querySelector('main#main h1');",
        )
        .await?;
    let shown = rig.browser.text(".user-btn").await?.unwrap_or_default();
    assert!(shown.contains("olga"), "{shown}");
    assert_eq!(rig.browser.problems().await?, Vec::<String>::new());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_pages_that_differ_by_role_are_photographed_for_each_role_in_both_themes() -> Test {
    let rig = Rig::start("").await?;
    let pages = [
        ("overview", "/ui/"),
        ("calls", "/ui/calls"),
        ("contracts", "/ui/contracts"),
        ("dedup", "/ui/dedup"),
        ("clients", "/ui/clients"),
        ("nodes", "/ui/nodes"),
        ("config", "/ui/config"),
        ("audit", "/ui/audit"),
    ];
    let denied = |role: &str, page: &str| match (role, page) {
        ("viewer", "dedup") | ("viewer" | "operator", "config" | "audit") => 1,
        _allowed => 0,
    };
    for role in ["viewer", "operator", "admin"] {
        rig.sign_in_as(role).await?;
        for (name, path) in pages {
            rig.browser.goto(&format!("{}{path}", rig.base)).await?;
            rig.browser
                .until_true(
                    "the page",
                    WAIT,
                    "return !!document.querySelector('main#main h1');",
                )
                .await?;
            for (theme, dark) in [("light", false), ("dark", true)] {
                rig.browser.theme(dark).await?;
                rig.browser
                    .screenshot(&screens().join(role).join(theme).join(format!("{name}.png")))
                    .await?;
            }
            assert_eq!(
                rig.browser.count(".problem-forbidden").await?,
                denied(role, name),
                "{role} on {name}"
            );
            assert_eq!(
                rig.browser.problems().await?,
                Vec::<String>::new(),
                "{role} on {name}"
            );
        }
    }
    Ok(())
}
