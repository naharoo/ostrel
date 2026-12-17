//! The UI in a real Firefox, against a dev node that has a call waiting for a Responder: every page loads with
//! nothing wrong in it and is photographed in both themes, the session cookie is the one a dev node sets over
//! plain http, the account menu opens, and an operator cancels the waiting call from its page and sees it end.
//!
//! The browser shares this test's network namespace, so these scenarios take the browser's ports one at a time:
//! run them with `--test-threads 1` (the filter is `m7_ui`).

use std::path::PathBuf;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use ostrel_e2e::browser::Browser;
use ostrel_e2e::dev_node::DevNode;
use ostrel_e2e::wait::GRACE;
use ostrel_e2e::waiting_billing::waiting_for_a_responder;
use ostrel_sdk::{CallHandle, Client, ClientId, ClientSecret, Config, Credentials, Endpoint};
use serde_json::json;

use crate::support::{BILLING_PACKAGE, Test, accepted, issue_call, node_binary};

/// A dev node with the billing contract, a call that waits for a Responder nobody started, and a browser.
struct Fixture {
    dev: DevNode,
    _caller: Client,
    call: CallHandle,
    browser: Browser,
}

async fn fixture() -> Result<Fixture, Box<dyn std::error::Error>> {
    let dev = DevNode::start_with(&node_binary(), Some(Duration::from_secs(60))).await?;
    let pushed = reqwest::Client::new()
        .post(format!("{}/api/v1/contracts:push", dev.control_url()))
        .bearer_auth("any-token-at-all")
        .json(&json!({
            "package": BILLING_PACKAGE,
            "descriptor_set": BASE64.encode(waiting_for_a_responder()?),
            "force": false,
        }))
        .send()
        .await?;
    assert_eq!(pushed.status().as_u16(), 200);
    let endpoint: Endpoint = dev.data_endpoint().parse()?;
    let caller = Client::connect(&Config::new(
        endpoint,
        Credentials::ClientSecret {
            client_id: "ui-caller".parse::<ClientId>()?,
            secret: ClientSecret::try_from("no-secret-is-checked".to_owned())?,
        },
    ))
    .await?;
    let call = accepted(&caller, issue_call("o-ui", Duration::from_secs(50))?).await?;
    let browser = Browser::start().await?;
    Ok(Fixture {
        dev,
        _caller: caller,
        call,
        browser,
    })
}

pub(crate) fn screens() -> PathBuf {
    std::env::var_os("OSTREL_SCREENSHOTS")
        .map_or_else(|| PathBuf::from("/work/.brief/screens-7b"), PathBuf::from)
}

pub(crate) const WAIT: Duration = Duration::from_secs(20);

mod pages {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn every_page_loads_with_nothing_wrong_and_is_photographed_in_both_themes() -> Test {
        let fixture = fixture().await?;
        let base = fixture.dev.control_url();
        let call = fixture.call.call_id();
        let pages = [
            ("overview", "/ui/".to_owned()),
            ("calls", "/ui/calls".to_owned()),
            ("calls-live", "/ui/calls?state=NON_TERMINAL".to_owned()),
            ("call", format!("/ui/calls/{call}")),
            ("ops", "/ui/ops".to_owned()),
            ("op", "/ui/ops/acme.billing.v1.Invoices%2FIssue".to_owned()),
            ("registrations", "/ui/registrations".to_owned()),
            ("contracts", "/ui/contracts".to_owned()),
            ("contract", format!("/ui/contracts/{BILLING_PACKAGE}")),
            (
                "revision",
                format!("/ui/contracts/{BILLING_PACKAGE}/revisions/1"),
            ),
            ("check", "/ui/contracts/check".to_owned()),
            ("dedup", "/ui/dedup".to_owned()),
            ("clients", "/ui/clients".to_owned()),
            ("nodes", "/ui/nodes".to_owned()),
            ("config", "/ui/config".to_owned()),
            ("audit", "/ui/audit".to_owned()),
        ];
        let mut found = Vec::new();
        for (name, path) in &pages {
            fixture.browser.goto(&format!("{base}{path}")).await?;
            fixture
                .browser
                .until_true(
                    "the page's main region",
                    WAIT,
                    "return !!document.querySelector('main#main h1');",
                )
                .await?;
            for (theme, dark) in [("light", false), ("dark", true)] {
                fixture.browser.theme(dark).await?;
                fixture
                    .browser
                    .screenshot(
                        &screens()
                            .join("admin")
                            .join(theme)
                            .join(format!("{name}.png")),
                    )
                    .await?;
            }
            let problems = fixture.browser.problems().await?;
            if !problems.is_empty() {
                found.push(format!("{name}: {problems:?}"));
            }
            let heading = fixture
                .browser
                .text("main#main h1")
                .await?
                .unwrap_or_default();
            assert!(!heading.trim().is_empty(), "{name} has no heading");
            assert_eq!(
                fixture.browser.count("main#main h1").await?,
                1,
                "{name} has one h1"
            );
        }
        assert_eq!(found, Vec::<String>::new());
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_dev_node_sets_its_session_cookie_over_plain_http_and_the_browser_keeps_it() -> Test {
        let fixture = fixture().await?;
        fixture
            .browser
            .goto(&format!("{}/ui/", fixture.dev.control_url()))
            .await?;
        fixture
            .browser
            .until_true(
                "the overview",
                WAIT,
                "return !!document.querySelector('main#main h1');",
            )
            .await?;

        let cookies = fixture.browser.cookies().await?;

        let session = cookies
            .iter()
            .find(|cookie| cookie["name"] == "ostrel_session")
            .expect("the browser keeps the dev session cookie");
        assert_eq!(session["httpOnly"], true);
        assert_eq!(session["secure"], false);
        assert_eq!(session["sameSite"], "Lax");
        assert_eq!(session["path"], "/");
        let readable = fixture
            .browser
            .run("return document.cookie;", Vec::new())
            .await?;
        assert_eq!(readable, "", "a script cannot read the session cookie");
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_account_menu_opens_by_its_button_and_the_theme_toggle_switches_the_scheme() -> Test
    {
        let fixture = fixture().await?;
        fixture
            .browser
            .goto(&format!("{}/ui/", fixture.dev.control_url()))
            .await?;
        fixture.browser.click(".user-btn").await?;
        fixture
            .browser
            .until_true(
                "the menu open",
                WAIT,
                "return document.querySelector('#user-menu').matches(':popover-open');",
            )
            .await?;
        fixture.browser.press_escape().await?;
        let before = fixture
            .browser
            .run(
                "return document.querySelector('meta[name=color-scheme]').content;",
                Vec::new(),
            )
            .await?;

        fixture.browser.click("[data-theme-toggle]").await?;

        let after = fixture
            .browser
            .run(
                "return document.querySelector('meta[name=color-scheme]').content;",
                Vec::new(),
            )
            .await?;
        assert_ne!(before, after);
        assert_eq!(fixture.browser.problems().await?, Vec::<String>::new());
        Ok(())
    }
}

mod actions {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn an_operator_cancels_the_waiting_call_from_its_page_and_sees_it_cancelled() -> Test {
        let fixture = fixture().await?;
        let page = format!(
            "{}/ui/calls/{}",
            fixture.dev.control_url(),
            fixture.call.call_id()
        );
        fixture.browser.goto(&page).await?;
        fixture
            .browser
            .until_true(
                "the call page",
                WAIT,
                "return !!document.querySelector('[commandfor=dlg-cancel]');",
            )
            .await?;

        fixture.browser.click("[commandfor=dlg-cancel]").await?;
        fixture
            .browser
            .until_true(
                "the dialog open",
                WAIT,
                "return document.querySelector('#dlg-cancel').open;",
            )
            .await?;
        fixture
            .browser
            .type_into("#dlg-cancel textarea[name=reason]", "the browser test")
            .await?;
        fixture
            .browser
            .click("#dlg-cancel button.btn-danger")
            .await?;

        fixture
            .browser
            .until_true(
                "the cancel shown in place",
                GRACE,
                "const r = document.querySelector('#action-result'); return !!r && r.textContent.includes('Cancel');",
            )
            .await?;
        let shown = fixture
            .browser
            .text("#action-result")
            .await?
            .unwrap_or_default();
        assert!(
            shown.contains("Cancelled") || shown.contains("Cancel requested"),
            "{shown}"
        );
        fixture.browser.goto(&page).await?;
        fixture
            .browser
            .until_true(
                "the call ended CANCELLED",
                GRACE,
                "return document.body.textContent.includes('CANCELLED');",
            )
            .await?;
        fixture
            .browser
            .screenshot(
                &screens()
                    .join("admin")
                    .join("light")
                    .join("call-cancelled.png"),
            )
            .await?;
        assert_eq!(fixture.browser.problems().await?, Vec::<String>::new());
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_cancel_is_reachable_and_operable_by_the_keyboard_alone() -> Test {
        let fixture = fixture().await?;
        fixture
            .browser
            .goto(&format!(
                "{}/ui/calls/{}",
                fixture.dev.control_url(),
                fixture.call.call_id()
            ))
            .await?;
        fixture
            .browser
            .until_true(
                "the call page",
                WAIT,
                "return !!document.querySelector('[commandfor=dlg-cancel]');",
            )
            .await?;

        let mut reached = false;
        for _ in 0..60 {
            fixture.browser.press_tab().await?;
            if fixture
                .browser
                .run(
                    "return document.activeElement.getAttribute('commandfor') === 'dlg-cancel';",
                    Vec::new(),
                )
                .await?
                .as_bool()
                == Some(true)
            {
                reached = true;
                break;
            }
        }

        assert!(reached, "Tab reaches the cancel button");
        Ok(())
    }
}

fn text_of(record: &serde_json::Value, pointer: &str) -> String {
    record
        .pointer(pointer)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_operator_who_logged_in_through_an_external_issuer_sees_the_policy_sources_and_cancels_a_running_call()
-> Test {
    use crate::ui_rig::Rig;
    use ostrel_e2e::warehouse::Behaviour;
    use ostrel_sdk::{Completion, OutcomeCode};

    const OP: &str = "acme.billing.v1.Invoices/Issue";
    let rig = Rig::start(&format!(
        "defaults:\n  op_policy:\n    attempt_timeout: 20s\n    progress_interval: 6s\ngroups:\n  overrides:\n    - ops: [\"{OP}\"]\n      group: warehouse\n      group_max_in_flight: 4\n"
    ))
    .await?;
    let layered =
        ostrel_e2e::descriptors::Contract::of(ostrel_testkit::billing_contract::DESCRIPTOR_SET)?
            .with_service_defaults("Invoices", |defaults| {
                defaults.progress_interval = Some("8s".to_owned());
            })?
            .with_op_options("Invoices", "Issue", |op| {
                op.timeout = Some("60s".to_owned());
            })?;
    rig.push_what_the_warehouse_serves(&layered.descriptor_set)
        .await?;
    let responder = crate::m7_acceptance::warehouse_of(&rig).await?;
    let caller = rig.caller().await?;
    let order = Behaviour::Hang.order_id("held-for-the-operator");
    let running = accepted(&caller, issue_call(&order, Duration::from_secs(50))?).await?;
    responder
        .event("the call starting", &format!("started {order}"), GRACE)
        .await?;

    rig.sign_in_as("operator").await?;
    rig.browser
        .goto(&format!(
            "{}/ui/ops/acme.billing.v1.Invoices%2FIssue",
            rig.base
        ))
        .await?;
    rig.browser
        .until_true(
            "the op page",
            WAIT,
            "return !!document.querySelector('main#main h1');",
        )
        .await?;
    let mut sources = Vec::new();
    for source in ["builtin", "cluster", "service", "op", "group_override"] {
        sources.push((
            source,
            rig.browser.count(&format!(".ly-{source}")).await? > 0,
        ));
    }
    rig.browser
        .screenshot(
            &screens()
                .join("operator")
                .join("light")
                .join("op-policy-sources.png"),
        )
        .await?;
    let page = format!("{}/ui/calls/{}", rig.base, running.call_id());
    rig.browser.goto(&page).await?;
    rig.browser
        .until_true(
            "the call page",
            WAIT,
            "return !!document.querySelector('[commandfor=dlg-cancel]');",
        )
        .await?;
    rig.browser.click("[commandfor=dlg-cancel]").await?;
    rig.browser
        .until_true(
            "the dialog open",
            WAIT,
            "return document.querySelector('#dlg-cancel').open;",
        )
        .await?;
    rig.browser
        .type_into(
            "#dlg-cancel textarea[name=reason]",
            "an operator from the issuer",
        )
        .await?;
    rig.browser.click("#dlg-cancel button.btn-danger").await?;
    rig.browser
        .until_true(
            "the cancel answered in place",
            GRACE,
            "const r = document.querySelector('#action-result'); return !!r && r.textContent.includes('Cancel');",
        )
        .await?;
    let told = running.result().await;

    assert_eq!(
        sources,
        ["builtin", "cluster", "service", "op", "group_override"].map(|source| (source, true))
    );
    let Completion::Failed(failure) = told else {
        return Err(format!("the caller was not told CANCELLED: {told:?}").into());
    };
    assert_eq!(failure.code(), OutcomeCode::Cancelled);
    let admin = rig.bearer("admin").await?;
    let audited: serde_json::Value = reqwest::Client::new()
        .get(format!(
            "{}/api/v1/audit?action=call.cancelled",
            rig.node.control_url()
        ))
        .bearer_auth(admin)
        .send()
        .await?
        .json()
        .await?;
    let records = audited["items"]
        .as_array()
        .ok_or("the audit lists no items")?;
    assert_eq!(records.len(), 1, "{audited}");
    assert_eq!(text_of(&records[0], "/actor/surface"), "ui");
    assert_eq!(text_of(&records[0], "/actor/subject"), "olga");
    assert_eq!(
        text_of(&records[0], "/details/reason"),
        "an operator from the issuer"
    );
    assert_eq!(text_of(&records[0], "/outcome"), "accepted");
    assert_eq!(rig.browser.problems().await?, Vec::<String>::new());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broadcast_call_shows_one_branch_per_group_and_a_streaming_call_shows_its_channels()
-> Test {
    use crate::ui_rig::Rig;
    use ostrel_e2e::raw_client::RawClient;
    use ostrel_e2e::warehouse::Behaviour;
    use ostrel_testkit::broadcast_contract::{self, Notices};
    use ostrel_testkit::example_contract::{self, FeedClient, pb};

    let rig = Rig::start("").await?;
    rig.push_all(&[
        (
            BILLING_PACKAGE,
            ostrel_testkit::billing_contract::DESCRIPTOR_SET,
        ),
        (example_contract::PACKAGE, example_contract::DESCRIPTOR_SET),
        (
            broadcast_contract::PACKAGE,
            broadcast_contract::DESCRIPTOR_SET,
        ),
    ])
    .await?;
    let mut responders = Vec::new();
    for group in ["east", "north", "south"] {
        responders.push(rig.responder(group, true, group == "east").await?);
    }
    let raw = RawClient::connect(
        &rig.data_endpoint(),
        ostrel_e2e::node_config::CLIENT_ID,
        ostrel_e2e::node_config::CLIENT_SECRET,
    )
    .await?;
    let stream = raw.invoke();
    let notice = Behaviour::by_group(
        "ui-broadcast",
        &[("south", &Behaviour::Panic("south-broke".to_owned()))],
    );
    stream
        .send(crate::broadcast::notice_header(
            Notices::ANNOUNCE,
            &notice,
            Duration::from_secs(50),
        )?)
        .await?;
    let mut stream = stream;
    let accepted = crate::support::accepted_frame(&mut stream).await?;
    let broadcast_id = accepted.call_id.clone();
    let done = crate::support::broadcast_final_of(&mut stream).await?;
    assert_eq!(done.branches.len(), 3);
    let caller = rig.caller().await?;
    let watching = FeedClient::new(&caller)
        .watch(pb::CancelOrderRequest {
            order_id: "forever".to_owned(),
        })
        .await?;
    responders
        .first()
        .ok_or("no responder")?
        .event("the stream starting", "started forever", GRACE)
        .await?;
    let stream_id = {
        let bearer = rig.bearer("viewer").await?;
        let listed: serde_json::Value = reqwest::Client::new()
            .get(format!(
                "{}/api/v1/calls?op={}&limit=5",
                rig.node.control_url(),
                "acme.orders.v1.Feed%2FWatch"
            ))
            .bearer_auth(bearer)
            .send()
            .await?
            .json()
            .await?;
        text_of(&listed["items"][0], "/callId")
    };

    rig.sign_in_as("viewer").await?;
    let mut shown = Vec::new();
    for (name, id) in [
        ("broadcast", broadcast_id.as_str()),
        ("streaming", stream_id.as_str()),
    ] {
        rig.browser
            .goto(&format!("{}/ui/calls/{id}", rig.base))
            .await?;
        rig.browser
            .until_true(
                "the call page",
                WAIT,
                "return !!document.querySelector('main#main h1');",
            )
            .await?;
        for (theme, dark) in [("light", false), ("dark", true)] {
            rig.browser.theme(dark).await?;
            rig.browser
                .screenshot(
                    &screens()
                        .join("viewer")
                        .join(theme)
                        .join(format!("call-{name}.png")),
                )
                .await?;
        }
        shown.push(rig.browser.text("main#main").await?.unwrap_or_default());
    }

    let branches = rig.browser.count(".branch").await?;
    let broadcast = &shown[0];
    for group in ["east", "north", "south"] {
        assert!(
            broadcast.contains(group),
            "the Broadcast page names {group}: {broadcast}"
        );
    }
    assert!(
        broadcast.contains("RESPONDER_FAILED") || broadcast.contains("Responder failed"),
        "{broadcast}"
    );
    assert!(broadcast.contains("OK"), "{broadcast}");
    assert_eq!(
        branches, 1,
        "a request-stream call has its `down` channel alone: {branches}"
    );
    let streaming = &shown[1];
    assert!(streaming.contains("Channels"), "{streaming}");
    assert!(streaming.contains("down"), "{streaming}");
    for fact in [
        "Last sequence",
        "Bytes sent",
        "Granted sequence",
        "Granted bytes",
    ] {
        assert!(streaming.contains(fact), "{fact}: {streaming}");
    }
    assert!(!broadcast.contains("Reveal result"), "{broadcast}");
    assert_eq!(rig.browser.problems().await?, Vec::<String>::new());
    drop(watching);
    Ok(())
}

mod a11y {
    use super::*;
    use crate::ui_rig::Populated;

    /// The roles a person may sign in with, which the pages answer each in their own way.
    const ROLES: [&str; 3] = ["viewer", "operator", "admin"];

    #[tokio::test(flavor = "multi_thread")]
    async fn every_page_has_no_axe_violation_in_either_theme_for_each_role() -> Test {
        let fixture = Populated::start().await?;
        let rig = &fixture.rig;
        let mut found = Vec::new();
        for role in ROLES {
            rig.sign_in_as(role).await?;
            for page in fixture.pages() {
                rig.browser
                    .goto(&format!("{}{}", rig.base, page.path))
                    .await?;
                rig.browser
                    .until_true(
                        "the page",
                        WAIT,
                        "return !!document.querySelector('main#main h1');",
                    )
                    .await?;
                for (theme, dark) in [("light", false), ("dark", true)] {
                    rig.browser.theme(dark).await?;
                    for violation in rig.browser.axe().await? {
                        found.push(format!("{role} {} {theme}: {violation}", page.name));
                    }
                }
                let problems = rig.browser.problems().await?;
                if !problems.is_empty() {
                    found.push(format!("{role} {}: {problems:?}", page.name));
                }
            }
        }
        assert_eq!(found, Vec::<String>::new());
        Ok(())
    }

    /// What a person who has only a keyboard meets on a page: the elements that take focus, in the order Tab
    /// visits them, whether each shows where focus is, and which of them Tab never reached.
    const TAB_SURVEY: &str = "
        const selector = 'a[href], button, input:not([type=hidden]), select, textarea, summary, [tabindex=\"0\"]';
        const visible = el => {
          if (el.disabled || el.closest('dialog:not([open])') || el.closest('[popover]:not(:popover-open)')) return false;
          const box = el.getBoundingClientRect();
          return box.width > 0 && box.height > 0 && getComputedStyle(el).visibility !== 'hidden';
        };
        window.__kb = [...document.querySelectorAll(selector)].filter(visible);
        return window.__kb.length;";

    const TAB_STOP: &str = "
        const el = document.activeElement;
        const at = window.__kb.indexOf(el);
        const style = getComputedStyle(el);
        const outlined = style.outlineStyle !== 'none' && parseFloat(style.outlineWidth) > 0;
        const shadowed = style.boxShadow !== 'none';
        return {at, outlined: outlined || shadowed, tag: el.tagName.toLowerCase(), name: (el.getAttribute('aria-label') || el.textContent || el.getAttribute('name') || '').trim().slice(0, 40), tabindex: el.getAttribute('tabindex')};";

    async fn survey(
        rig: &crate::ui_rig::Rig,
        path: &str,
    ) -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let mut found = Vec::new();
        rig.browser.goto(&format!("{}{path}", rig.base)).await?;
        rig.browser
            .until_true(
                "the page",
                WAIT,
                "return !!document.querySelector('main#main h1');",
            )
            .await?;
        let count = rig
            .browser
            .run(TAB_SURVEY, Vec::new())
            .await?
            .as_u64()
            .unwrap_or(0);
        let mut visited = Vec::new();
        for _ in 0..count + 3 {
            rig.browser.press_tab().await?;
            let mut stop = rig.browser.run(TAB_STOP, Vec::new()).await?;
            if stop["tag"] == json!("body") {
                break;
            }
            if stop["outlined"] != json!(true) {
                let settled = ostrel_e2e::wait::until("the focus shown", GRACE / 10, || async {
                    let now = rig.browser.run(TAB_STOP, Vec::new()).await.ok()?;
                    (now["outlined"] == json!(true)).then_some(now)
                })
                .await;
                if let Ok(now) = settled {
                    stop = now;
                }
            }
            let at = stop["at"].as_i64().unwrap_or(-1);
            let named = format!("{} {:?}", stop["tag"], stop["name"]);
            if at < 0 {
                found.push(format!(
                    "{path}: focus rests on something the survey did not list: {named}"
                ));
                continue;
            }
            if stop["outlined"] != json!(true) {
                found.push(format!("{path}: {named} shows no focus"));
            }
            if !stop["tabindex"].is_null() && stop["tabindex"] != json!("0") {
                found.push(format!("{path}: {named} has a tabindex of its own"));
            }
            visited.push(at);
        }
        let first_pass: Vec<i64> = visited.iter().copied().take_while(|at| *at >= 0).collect();
        let mut ordered = first_pass.clone();
        ordered.sort_unstable();
        ordered.dedup();
        for index in 0..i64::try_from(count)? {
            if !visited.contains(&index) {
                found.push(format!(
                    "{path}: Tab never reached element {index} of {count}"
                ));
            }
        }
        let backwards = visited.windows(2).filter(|pair| pair[1] <= pair[0]).count();
        if backwards > 0 {
            found.push(format!(
                "{path}: Tab visits out of document order: {visited:?}"
            ));
        }
        Ok(found)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn every_control_of_a_page_is_reached_by_tab_in_document_order_with_a_visible_focus()
    -> Test {
        let fixture = Populated::start().await?;
        let rig = &fixture.rig;
        let mut found = Vec::new();
        for role in ["viewer", "operator", "admin"] {
            rig.sign_in_as(role).await?;
            for page in fixture.pages() {
                found.extend(
                    survey(rig, &page.path)
                        .await?
                        .into_iter()
                        .map(|finding| format!("{role}: {finding}")),
                );
            }
        }
        assert_eq!(found, Vec::<String>::new());
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_cancel_of_a_call_and_the_account_menu_open_and_close_by_keyboard_and_focus_returns()
    -> Test {
        let fixture = Populated::start().await?;
        let rig = &fixture.rig;
        rig.sign_in_as("operator").await?;
        rig.browser
            .goto(&format!("{}/ui/calls/{}", rig.base, fixture.running))
            .await?;
        rig.browser
            .until_true(
                "the call page",
                WAIT,
                "return !!document.querySelector('[commandfor=dlg-cancel]');",
            )
            .await?;
        let focused_is = |selector: &'static str| async move {
            format!(
                "return !!document.activeElement && document.activeElement.matches('{selector}');"
            )
        };

        for _ in 0..80 {
            rig.browser.press_tab().await?;
            if rig
                .browser
                .run(&focused_is("[commandfor=dlg-cancel]").await, Vec::new())
                .await?
                == json!(true)
            {
                break;
            }
        }
        rig.browser.press_enter().await?;
        rig.browser
            .until_true(
                "the dialog open",
                WAIT,
                "return document.querySelector('#dlg-cancel').open;",
            )
            .await?;
        let inside = rig
            .browser
            .run(
                "return document.querySelector('#dlg-cancel').contains(document.activeElement);",
                Vec::new(),
            )
            .await?;
        rig.browser.press_escape().await?;
        rig.browser
            .until_true(
                "the dialog closed",
                WAIT,
                "return !document.querySelector('#dlg-cancel').open;",
            )
            .await?;
        let back = rig
            .browser
            .run(&focused_is("[commandfor=dlg-cancel]").await, Vec::new())
            .await?;
        rig.browser
            .run("document.querySelector('.user-btn').focus();", Vec::new())
            .await?;
        rig.browser.press_enter().await?;
        rig.browser
            .until_true(
                "the menu open",
                WAIT,
                "return document.querySelector('#user-menu').matches(':popover-open');",
            )
            .await?;
        rig.browser.press_escape().await?;
        rig.browser
            .until_true(
                "the menu closed",
                WAIT,
                "return !document.querySelector('#user-menu').matches(':popover-open');",
            )
            .await?;

        assert_eq!(
            inside,
            json!(true),
            "focus moves into the dialog that opened"
        );
        assert_eq!(
            back,
            json!(true),
            "focus returns to the button that opened it"
        );
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn no_state_is_told_by_colour_alone_and_every_form_control_has_a_name() -> Test {
        let fixture = Populated::start().await?;
        let rig = &fixture.rig;
        rig.sign_in_as("admin").await?;
        let mut found = Vec::new();
        for page in fixture.pages() {
            rig.browser
                .goto(&format!("{}{}", rig.base, page.path))
                .await?;
            rig.browser
                .until_true(
                    "the page",
                    WAIT,
                    "return !!document.querySelector('main#main h1');",
                )
                .await?;
            let bare = rig
                .browser
                .run(
                    "return [...document.querySelectorAll('.badge, .tag, .oc, .ly, .state, [class*=\"state-\"]')]
                       .filter(el => !el.textContent.trim() && !el.getAttribute('aria-label') && !el.querySelector('.visually-hidden'))
                       .map(el => el.className);",
                    Vec::new(),
                )
                .await?;
            let unnamed = rig
                .browser
                .run(
                    "return [...document.querySelectorAll('input:not([type=hidden]), select, textarea')]
                       .filter(el => !(el.labels && el.labels.length) && !el.getAttribute('aria-label') && !el.getAttribute('aria-labelledby'))
                       .map(el => el.outerHTML.slice(0, 80));",
                    Vec::new(),
                )
                .await?;
            for (what, list) in [
                ("a state with no text", bare),
                ("a control with no name", unnamed),
            ] {
                if list.as_array().is_some_and(|items| !items.is_empty()) {
                    found.push(format!("{}: {what}: {list}", page.name));
                }
            }
        }
        assert_eq!(found, Vec::<String>::new());
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_sign_in_page_a_problem_page_and_an_open_dialog_have_no_axe_violation() -> Test {
        let fixture = Populated::start().await?;
        let rig = &fixture.rig;
        let mut found = Vec::new();
        let mut check = |what: &str, shown: Vec<String>| {
            found.extend(
                shown
                    .into_iter()
                    .map(|violation| format!("{what}: {violation}")),
            );
        };

        rig.browser.forget_cookies().await?;
        rig.browser.goto(&format!("{}/ui/", rig.base)).await?;
        rig.browser
            .until_true(
                "the sign-in page",
                WAIT,
                "return !!document.querySelector('a.btn-primary');",
            )
            .await?;
        let buttons = rig
            .browser
            .count("main a, main button, main input, form")
            .await?;
        for (theme, dark) in [("light", false), ("dark", true)] {
            rig.browser.theme(dark).await?;
            check(&format!("sign-in {theme}"), rig.browser.axe().await?);
        }
        rig.sign_in_as("admin").await?;
        rig.browser
            .goto(&format!(
                "{}/ui/calls/c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01",
                rig.base
            ))
            .await?;
        rig.browser
            .until_true(
                "the problem page",
                WAIT,
                "return !!document.querySelector('.problem');",
            )
            .await?;
        for (theme, dark) in [("light", false), ("dark", true)] {
            rig.browser.theme(dark).await?;
            check(&format!("not found {theme}"), rig.browser.axe().await?);
        }
        for (name, path, trigger, dialog) in [
            (
                "cancel",
                format!("/ui/calls/{}", fixture.running),
                "[commandfor=dlg-cancel]",
                "#dlg-cancel",
            ),
            (
                "bulk cancel",
                "/ui/calls?state=NON_TERMINAL".to_owned(),
                "[commandfor=dlg-bulk]",
                "#dlg-bulk",
            ),
            (
                "delete contract",
                format!("/ui/contracts/{}", crate::ui_rig::PACKAGE),
                "[commandfor=dlg-delete]",
                "#dlg-delete",
            ),
        ] {
            rig.browser.goto(&format!("{}{path}", rig.base)).await?;
            rig.browser
                .until_true(
                    "the page",
                    WAIT,
                    &format!("return !!document.querySelector('{trigger}');"),
                )
                .await?;
            rig.browser.click(trigger).await?;
            rig.browser
                .until_true(
                    "the dialog",
                    WAIT,
                    &format!("return document.querySelector('{dialog}').open;"),
                )
                .await?;
            for (theme, dark) in [("light", false), ("dark", true)] {
                rig.browser.theme(dark).await?;
                check(&format!("{name} dialog {theme}"), rig.browser.axe().await?);
            }
        }

        assert_eq!(buttons, 1, "the sign-in page offers one action and no form");
        assert_eq!(found, Vec::<String>::new());
        Ok(())
    }
}

mod reference {
    use super::*;
    use crate::ui_rig::Populated;

    /// Where the reference pages are, which a static server of the scenario hands the browser.
    fn reference_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/design/ui")
    }

    async fn serve_reference()
    -> Result<(u16, tokio::task::JoinHandle<()>), Box<dyn std::error::Error>> {
        use axum::http::{StatusCode, Uri, header};
        use axum::response::IntoResponse as _;
        let handler = |uri: Uri| async move {
            let name = uri.path().trim_start_matches('/');
            let name = if name.is_empty() { "index.html" } else { name };
            if name.contains("..") || name.contains('/') {
                return StatusCode::NOT_FOUND.into_response();
            }
            let kind = match name.rsplit('.').next() {
                Some("html") => "text/html; charset=utf-8",
                Some("css") => "text/css",
                Some("js") => "text/javascript",
                _other => "application/octet-stream",
            };
            match std::fs::read(reference_dir().join(name)) {
                Ok(bytes) => ([(header::CONTENT_TYPE, kind)], bytes).into_response(),
                Err(_missing) => StatusCode::NOT_FOUND.into_response(),
            }
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let task = tokio::spawn(async move {
            let served = axum::serve(listener, axum::Router::new().fallback(handler)).await;
            drop(served);
        });
        Ok((port, task))
    }

    fn review_dir() -> PathBuf {
        screens().join("reference-review")
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn every_page_is_shown_beside_its_reference_page_in_both_themes_for_each_role() -> Test {
        let fixture = Populated::start().await?;
        let rig = &fixture.rig;
        let (port, _server) = serve_reference().await?;
        let mut shots: Vec<(String, String, &'static str, &'static str)> = Vec::new();
        let browser = &rig.browser;

        for role in ["viewer", "operator", "admin"] {
            rig.sign_in_as(role).await?;
            for page in fixture.pages() {
                if !page.by_role && role != "admin" {
                    continue;
                }
                for (theme, dark) in [("light", false), ("dark", true)] {
                    browser
                        .goto(&format!(
                            "http://127.0.0.1:{port}/{}?role={role}",
                            page.reference
                        ))
                        .await?;
                    browser
                        .until_true(
                            "the reference",
                            WAIT,
                            "return !!document.querySelector('main, #main');",
                        )
                        .await?;
                    browser.theme(dark).await?;
                    let base = review_dir().join(page.name);
                    browser
                        .screenshot(&base.join(format!("{role}-{theme}-reference.png")))
                        .await?;
                    browser.goto(&format!("{}{}", rig.base, page.path)).await?;
                    browser
                        .until_true(
                            "the built page",
                            WAIT,
                            "return !!document.querySelector('main#main h1');",
                        )
                        .await?;
                    browser.theme(dark).await?;
                    browser
                        .screenshot(&base.join(format!("{role}-{theme}-built.png")))
                        .await?;
                    shots.push((page.name.to_owned(), role.to_owned(), theme, page.reference));
                }
            }
        }
        // The pages with no role of their own: the sign-in page and the state a problem page shows.
        browser.forget_cookies().await?;
        for (name, reference, built) in [("signin", "signin.html", format!("{}/ui/", rig.base))] {
            for (theme, dark) in [("light", false), ("dark", true)] {
                browser
                    .goto(&format!("http://127.0.0.1:{port}/{reference}"))
                    .await?;
                browser.theme(dark).await?;
                browser
                    .screenshot(
                        &review_dir()
                            .join(name)
                            .join(format!("none-{theme}-reference.png")),
                    )
                    .await?;
                browser.goto(&built).await?;
                browser
                    .until_true(
                        "the sign-in page",
                        WAIT,
                        "return !!document.querySelector('main#main h1, main h1');",
                    )
                    .await?;
                browser.theme(dark).await?;
                browser
                    .screenshot(
                        &review_dir()
                            .join(name)
                            .join(format!("none-{theme}-built.png")),
                    )
                    .await?;
                shots.push((name.to_owned(), "none".to_owned(), theme, "signin.html"));
            }
        }

        assert!(shots.len() >= 17 * 2 + 2, "{}", shots.len());
        Ok(())
    }
}
