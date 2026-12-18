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
use serde_json::{Value, json};

/// The member `key` of `value`, null where it has none.
fn member<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.get(key).unwrap_or(&Value::Null)
}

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
    std::env::var_os("OSTREL_SCREENSHOTS").map_or_else(
        || PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("screens-7b"),
        PathBuf::from,
    )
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
                "const b = document.querySelector('.status-strip .badge.oc'); return !!b && b.textContent.trim() === 'CANCELLED';",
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

fn text_of(record: &Value, pointer: &str) -> String {
    record
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

#[tokio::test(flavor = "multi_thread")]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario told in the order it happens: the login, the pages read and the cancel share one browser session"
)]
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
    let records = rig.audit_records("call.cancelled", 1).await?;
    assert_eq!(records.len(), 1, "{records:?}");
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
#[expect(
    clippy::too_many_lines,
    reason = "one scenario told in the order it happens: both calls are held open on the same cluster and browser session"
)]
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
        let listed: Value = reqwest::Client::new()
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
    let mut branches = Vec::new();
    let mut branch_texts = Value::Null;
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
        branches.push(rig.browser.count(".branch").await?);
        if name == "broadcast" {
            branch_texts = rig
                .browser
                .run(
                    "return [...document.querySelectorAll('.branch')].map(b => [b.querySelector('.branch-title').textContent.trim(), (b.querySelector('.oc') || {textContent: ''}).textContent.trim()]);",
                    Vec::new(),
                )
                .await?;
        }
    }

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
        branches,
        [3, 1],
        "three branches on the Broadcast page, the `down` channel alone on the streaming page"
    );
    assert_eq!(
        branch_texts,
        json!([
            ["east", "OK"],
            ["north", "OK"],
            ["south", "RESPONDER_FAILED"]
        ]),
        "each branch names its group and its outcome"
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
    async fn what_a_reveal_showed_is_still_there_after_the_page_polled() -> Test {
        let fixture = Populated::start().await?;
        let rig = &fixture.rig;
        rig.sign_in_as("admin").await?;
        rig.browser
            .goto(&format!("{}/ui/calls/{}", rig.base, fixture.running))
            .await?;
        rig.browser
            .until_true(
                "the reveal offered",
                WAIT,
                "return !!document.querySelector('form[hx-post$=\"/payload\"] button');",
            )
            .await?;
        rig.browser
            .click("form[hx-post$=\"/payload\"] button")
            .await?;
        rig.browser
            .until_true(
                "the answer of the reveal in place",
                WAIT,
                "return document.querySelector('#reveal-out').textContent.trim().length > 0;",
            )
            .await?;
        let shown = rig.browser.text("#reveal-out").await?.unwrap_or_default();
        rig.browser
            .run(
                "document.getElementById('live').dataset.beforePoll = '1'; return true;",
                Vec::new(),
            )
            .await?;
        rig.browser
            .until_true(
                "the live region replaced by a poll",
                WAIT,
                "const live = document.getElementById('live'); return !!live && !live.dataset.beforePoll;",
            )
            .await?;
        let after = rig.browser.text("#reveal-out").await?.unwrap_or_default();

        assert_eq!(after, shown, "the poll left the reveal as it was");
        Ok(())
    }

    /// Whether `rule` is one axe may leave undecided, each for the reason it was settled by other means.
    ///
    /// The avatar's text sits on a gradient axe cannot measure, whose lighter stop (#4f60e6) holds white at
    /// 5.06:1 and whose darker (#2f3db0) at 8.69:1, both above the 4.5:1 of WCAG AA for text. A detail of an
    /// audit event is the text colour on the surface over a muted key, both pairs of `contrast.py`'s tokens, and
    /// axe cannot settle the cell's overlap with its scrolling row.
    fn may_stay_undecided(rule: &str) -> bool {
        let Some(targets) = rule.strip_prefix("color-contrast (serious): ") else {
            return false;
        };
        targets.split(", ").all(|target| {
            target == ".avatar" || target.contains("td[data-label=\"Details\"] > div")
        })
    }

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
                    let report = rig.browser.axe_report(crate::axe::AXE_CORE).await?;
                    for violation in report.violations {
                        found.push(format!("{role} {} {theme}: {violation}", page.name));
                    }
                    for rule in report.incomplete {
                        if !may_stay_undecided(&rule) {
                            found.push(format!(
                                "{role} {} {theme}: axe could not decide {rule}",
                                page.name
                            ));
                        }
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
            if *member(&stop, "tag") == json!("body") {
                break;
            }
            if *member(&stop, "outlined") != json!(true) {
                let settled = ostrel_e2e::wait::until("the focus shown", GRACE / 10, || async {
                    let now = rig.browser.run(TAB_STOP, Vec::new()).await.ok()?;
                    (*member(&now, "outlined") == json!(true)).then_some(now)
                })
                .await;
                if let Ok(now) = settled {
                    stop = now;
                }
            }
            let at = member(&stop, "at").as_i64().unwrap_or(-1);
            let named = format!("{} {:?}", member(&stop, "tag"), member(&stop, "name"));
            if at < 0 {
                found.push(format!(
                    "{path}: focus rests on something the survey did not list: {named}"
                ));
                continue;
            }
            if *member(&stop, "outlined") != json!(true) {
                found.push(format!("{path}: {named} shows no focus"));
            }
            if !member(&stop, "tabindex").is_null() && *member(&stop, "tabindex") != json!("0") {
                found.push(format!("{path}: {named} has a tabindex of its own"));
            }
            visited.push(at);
        }
        for index in 0..i64::try_from(count)? {
            if !visited.contains(&index) {
                found.push(format!(
                    "{path}: Tab never reached element {index} of {count}"
                ));
            }
        }
        let backwards = visited
            .windows(2)
            .filter(|pair| matches!(pair, [before, after] if after <= before))
            .count();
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
            check(
                &format!("sign-in {theme}"),
                rig.browser.axe(crate::axe::AXE_CORE).await?,
            );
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
            check(
                &format!("not found {theme}"),
                rig.browser.axe(crate::axe::AXE_CORE).await?,
            );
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
                check(
                    &format!("{name} dialog {theme}"),
                    rig.browser.axe(crate::axe::AXE_CORE).await?,
                );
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

    /// What each built page departs from its reference page in, each line saying which kind it is: `[list]` is a
    /// row of the milestone's "What the prototype shows that the product will not, or not as shown", `[decided]` is
    /// a departure an ADR decided, and `[NEW]` is a departure the maintainer has not been told of before this review.
    const DEPARTURES: &[(&str, &[&str])] = &[
        (
            "overview",
            &[
                "[list] The Traffic chart, the notes and sparklines under the counts, the per-node sparkline, \"the queue has grown for a minute\" are dropped; Recent calls is the calls in progress; nodes are named by id; the rail's badges and the problem pill come from current values and are absent while nothing is wrong.",
                "[decided] \"Jump to…\" is a link to the calls, \"Find a call\"; free credits per group are text, not bars.",
                "[NEW] The Capacity panel is \"Free credits per group\" and sits under the calls; the links of the panels read \"All calls in progress\" and \"All nodes\" where the reference says \"Details\".",
            ],
        ),
        (
            "calls",
            &[
                "[list] The canned answer of Cancel matching is the route's real one; Previous and Next go by the cursors visited.",
                "[decided] The search box is a link.",
                "[NEW] Since starts at \"Any time\" where the reference starts at 1 h: the Admin API has no default window, and a default would hide calls.",
                "[NEW] Cancel matching is disabled until a filter is named, since the route refuses an empty filter; the reference shows it enabled.",
                "[NEW] No \"Clear\" link beside Apply.",
            ],
        ),
        (
            "calls-empty",
            &[
                "[NEW] The empty state says \"No call matches\" with a generic sentence and no \"Clear the filters\" button, and its icon is the calls glyph, not a magnifier.",
            ],
        ),
        (
            "call-running",
            &[
                "[list] The cause of a lost lease in brackets is not shown; the progress bar and the deadline bar are text (\"Deadline in 7 s\") or absent until the Handler reports progress.",
                "[decided] The attempts are drawn on a time axis of SVG shapes from admission to the deadline (to the end of the last attempt on a finished call), without the reference's `#n` text in each bar or its tick labels (admitted, now, deadline); a bar's number and outcome are its title, and the list below says the same.",
                "[NEW] The status strip does not say \"Attempt 2 of up to 4\" or the group; the Attempts panel says \"1 · 0 retries · 0 redeliveries\".",
                "[NEW] An attempt shows its client and group where the reference shows the instance and the node by pod name; the instance label appears when the registration has one.",
                "[NEW] The Payloads panel is \"Reveal\", naming the role it needs; it does not say that an op is not inspectable (the route says so on the reveal, in place).",
            ],
        ),
        (
            "call-done",
            &[
                "[list] Reveal request is not offered on a finished call (§27.5), only Reveal result.",
                "[decided] The attempts are drawn on a time axis of SVG shapes from admission to the deadline (to the end of the last attempt on a finished call), without the reference's `#n` text in each bar or its tick labels (admitted, now, deadline); a bar's number and outcome are its title, and the list below says the same.",
                "[NEW] No \"took 2.7 s\" durations, no \"retry 1 scheduled after 1.84 s backoff\" or \"a different Responder\" lines, no \"Pinned group\" row and no \"look up\" link beside the idempotency key.",
            ],
        ),
        (
            "ops",
            &[
                "[list] \"Find INVALID only\" filters the whole listing the UI reads (the Find box and the INVALID-only box, here).",
                "[NEW] The Queued column is not built on the list (the Overview and the rail show the queue); an INVALID row has no red mark at its start; the deprecated tag sits beside the name, not under Validity; the Pattern column follows Validity.",
            ],
        ),
        (
            "op",
            &[
                "[decided] The groups' free credits are numbers, not bars.",
                "[list] Running is the sum of `runningAttempts` of the op's groups.",
                "[NEW] The effective policy is one alphabetical table of the route's flat map, not grouped under ROUTING and TIME headings; the subtitle gives the raw pattern, dispatch and delivery names; the layer badges carry no glyph before the name.",
                "[NEW] The Groups panel has no Queued row and the strip has no \"out of credits\" pill (the Overview's Needs attention names a group out of credits).",
            ],
        ),
        (
            "registrations",
            &[
                "[list] The Last minute column and \"leases renew every 5 s\" are dropped; Queued is from the counts.",
                "[decided] Credits are text, not bars.",
                "[NEW] No Contract, Running or Advertised-credits-bar column in the Groups table; no Op, Group or Node filters although the route takes them; no banner for a group without credits.",
                "[NEW] The registrations table lists every op of a registration in full where the reference says \"3 ops\"; with many columns the Remove button needs the table's horizontal scroll at 1440 px.",
            ],
        ),
        (
            "contracts",
            &[
                "[NEW] The Revision column's \"forced\" tag is shown only when the revision was forced (as the reference does); the Deprecated count is folded into the Ops cell as \"(1 deprecated)\" rather than a column of its own.",
            ],
        ),
        (
            "contract",
            &[
                "[list] The `.proto` text is the output of 7b's renderer, not the sample, shown under Source with a note that comments are not kept.",
                "[NEW] The in-page tabs (Ops, Revisions, .proto) are not built: the three panels are on the page; the \"Latest\" panel (hash, pushed by, forced) is folded into the revisions table; the revisions sit beside the ops, not under them.",
            ],
        ),
        (
            "contract-diff",
            &[
                "[NEW] No \"Revision / against\" pickers and Compare button (the revisions table links each diff); the verdict is a badge (\"compatible\" / \"breaking\") where the reference has a callout sentence naming the count; the structural changes read as the reference's but their count line and \"Breaking changes\" subtitle are not shown.",
            ],
        ),
        (
            "contract-check",
            &[
                "[list] No result is kept: \"Last result\" is replaced by the answer of the check just made, shown in place.",
                "[NEW] One column, not two; Package is asked first and Descriptor set second (the reference asks the file first and the package as optional); the helper line for `buf build` / `protoc` and the note \"A check changes nothing. Pushing is done from CI\" are not shown.",
            ],
        ),
        (
            "dedup",
            &[
                "[NEW] Op is a text box where the reference has a select; the Key and Record panels are one row of a form, and the Record panel appears only after a lookup.",
            ],
        ),
        (
            "clients",
            &[
                "[NEW] Status is a badge where the reference has a check mark and the word; the subtitle is a sentence where the reference counts the clients.",
            ],
        ),
        (
            "nodes",
            &[
                "[list] Node names are ids; Calls / s and \"3 nodes on redis (sentinel)\" are dropped (the Backend's kind is the admin's, from the config); Started is relative.",
                "[NEW] The \"previous\" version tag is not shown; the Listeners table folds user auth into the Client auth cell and tells TLS as yes/no, where the reference has a column each with marks.",
            ],
        ),
        (
            "config",
            &[
                "[list] \"Same on all 3 nodes\" is dropped: a node knows its own hash alone.",
                "[NEW] The document is shown pretty-printed without line numbers, under its hash; the Read-only note is one sentence.",
            ],
        ),
        (
            "audit",
            &[
                "[NEW] Action is a text box and Since is not offered (the route takes `since`); the Details cell is `name: value` text where the reference lays the pairs out; the Trace column is not shown (the route answers `traceId`); Who and Surface are columns where the reference stacks them.",
            ],
        ),
        ("signin", &[]),
    ];

    fn index_of(shots: &[(String, String, &'static str, &'static str)]) -> String {
        let mut parts: Vec<String> = vec![String::from(
            "# The built pages beside their reference pages\n\nEach row pairs the reference page of `docs/design/ui/` (left) with the built page (right), at one viewport (1440 x 1000), in both themes and, where a page differs by role, for each role. `[list]` marks a departure that the milestone's \"What the prototype shows that the product will not, or not as shown\" already lists, `[decided]` one that an ADR records, and `[NEW]` one this review found and that the maintainer is told of here for the first time.\n\n",
        )];
        for (name, departures) in DEPARTURES {
            let mine: Vec<&(String, String, &'static str, &'static str)> =
                shots.iter().filter(|shot| shot.0 == *name).collect();
            let reference = mine.first().map_or("", |shot| shot.3);
            parts.push(format!(
                "## {name}\n\nReference: `{reference}`.\n\nDepartures:\n\n"
            ));
            if departures.is_empty() {
                parts.push("- None: the page is the reference's as decision 45 corrected it; only the issuer's host and the cluster's name differ, which are this cluster's.\n".to_owned());
            }
            for departure in *departures {
                parts.push(format!("- {departure}\n"));
            }
            parts.push("\n| reference | built |\n|---|---|\n".to_owned());
            for (_name, role, theme, _reference) in mine {
                parts.push(format!(
                    "| ![{role} {theme} reference]({name}/{role}-{theme}-reference.png) | ![{role} {theme} built]({name}/{role}-{theme}-built.png) |\n"
                ));
            }
            parts.push("\n".to_owned());
        }
        parts.push(NO_REFERENCE.to_owned());
        parts.concat()
    }

    /// The two pages the reference has no page for, as they are built, for the maintainer's review.
    const NO_REFERENCE: &str = "## A Broadcast call and a streaming call (no reference page)\n\nBoth are built in the reference's style (decision 44) and are shown here for the maintainer's review: [Broadcast, light](../viewer/light/call-broadcast.png), [Broadcast, dark](../viewer/dark/call-broadcast.png), [streaming, light](../viewer/light/call-streaming.png), [streaming, dark](../viewer/dark/call-streaming.png).\n\n**A Broadcast call** (`Notices/Announce` to three groups, one of which fails). The status strip gives the call's state, when it was admitted, its deadline and the decided outcome (`INCOMPLETE`). A *Collect* panel names the collect rule (`ALL`, or `QUORUM` with its number), the decided outcome and one line per group with that branch's outcome (`east OK`, `north OK`, `south RESPONDER_FAILED`). Below it is one panel per group, headed by the group's name and the branch's state, with its attempt number, retries and redeliveries, its outcome and its attempts (who claimed it and when). The *Call* panel on the right is the unary page's, and an *Outcome* panel gives the call's code, whether it executed and the attempts summed over the branches. A finished Broadcast offers no reveal, since the results of a Broadcast are never shown; a running one offers the request's reveal to an admin. Each branch draws its attempts on a time axis of its own, as the unary page does, and a branch no Responder claimed draws none.\n\n**A streaming call** (`Feed/Watch`, a request-stream, held open by its Responder). The strip gives the state and the deadline. A *Channels* panel holds one panel per channel the pattern has (`down` for a request-stream, `up` for a stream-request, both for a channel), each with its *open* or *half-closed* tag, its last sequence, the bytes sent, the granted sequence and the granted bytes, and never an item. An *Attempt* panel lists the attempt. No reveal is offered, since no payload of a stream is ever shown. The page polls while the call is not over.\n";

    #[test]
    fn every_departure_of_the_review_says_which_kind_it_is_and_every_page_has_its_say() {
        for (name, departures) in DEPARTURES {
            for departure in *departures {
                assert!(
                    ["[list] ", "[decided] ", "[NEW] "]
                        .iter()
                        .any(|kind| departure.starts_with(kind)),
                    "{name}: {departure}"
                );
            }
        }
        let pages = [
            "overview",
            "calls",
            "calls-empty",
            "call-running",
            "call-done",
            "ops",
            "op",
            "registrations",
            "contracts",
            "contract",
            "contract-diff",
            "contract-check",
            "dedup",
            "clients",
            "nodes",
            "config",
            "audit",
            "signin",
        ];
        let written: Vec<&str> = DEPARTURES.iter().map(|(name, _)| *name).collect();
        assert_eq!(written, pages);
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

        let expected: usize = fixture
            .pages()
            .iter()
            .map(|page| if page.by_role { 3 } else { 1 } * 2)
            .sum::<usize>()
            + 2;
        assert_eq!(shots.len(), expected);
        let index = index_of(&shots);
        std::fs::write(review_dir().join("INDEX.md"), index)?;
        Ok(())
    }
}
