//! A real Firefox for the tests of the UI: a Selenium standalone container that shares the network namespace of
//! the test, so that the browser reaches a node and an issuer on loopback as a person on that machine would, and
//! a small W3C `WebDriver` client over `HTTP` (the crate already speaks it; no `WebDriver` crate is needed).

use std::path::Path;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};
use testcontainers::core::WaitFor;
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt as _};

use crate::wait::{GRACE, Stalled, until};

/// Firefox 162 on Selenium, pinned by digest so that no result of the browser tests changes without a change here.
/// The reference is `IMAGE:TAG`, which is `selenium/standalone-firefox@sha256:<digest>`.
const IMAGE: &str = "selenium/standalone-firefox@sha256";
const TAG: &str = "d421ca0bd99ec42f00a11bbf0a440b5427a1a1a912ab976c5f102c07453d04a6";

/// Names the network namespace the browser joins: that of the container the tests run in (`HOSTNAME`), or, where
/// this is `host`, the host's own, for a runner that runs the tests outside a container.
const NETWORK_ENV: &str = "OSTREL_E2E_BROWSER_NETWORK";
const ELEMENT_KEY: &str = "element-6066-11e4-a52e-4f735466cecf";
const SHARED_MEMORY: u64 = 2 * 1024 * 1024 * 1024;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);

/// The script that runs axe over the page and gives the violations: the rules of WCAG 2.0 to 2.2 at levels A and AA
/// and axe's best practices.
fn axe_run_script() -> String {
    "const done = arguments[arguments.length - 1]; \
     axe.run(document, {runOnly: {type: 'tag', values: [\"wcag2a\", \"wcag2aa\", \"wcag21a\", \"wcag21aa\", \"wcag22aa\", \"best-practice\"]}}) \
       .then(result => done({violations: result.violations, incomplete: result.incomplete}), error => done({failed: String(error)}));"
        .to_owned()
}

/// Each violation as `rule (impact): the elements it names`.
/// What axe found on a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AxeReport {
    /// Rules the page breaks.
    pub violations: Vec<String>,
    /// Rules axe could not decide for the page.
    pub incomplete: Vec<String>,
}

fn violations_of(found: &Value) -> Vec<String> {
    found
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|violation| {
            let targets: Vec<String> = violation["nodes"]
                .as_array()
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .map(|node| {
                    node["target"]
                        .as_array()
                        .map_or(&[][..], Vec::as_slice)
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect();
            format!(
                "{} ({}): {}",
                violation["id"].as_str().unwrap_or("?"),
                violation["impact"].as_str().unwrap_or("?"),
                targets.join(", ")
            )
        })
        .collect()
}

/// Why the browser could not be had or did not do what a scenario asked.
#[derive(Debug, thiserror::Error)]
pub enum BrowserError {
    #[error("the browser container did not start: {0}")]
    Container(#[from] testcontainers::TestcontainersError),
    #[error("the browser cannot be reached: {0}")]
    Http(#[from] reqwest::Error),
    #[error("the browser refused: {0}")]
    Refused(String),
    #[error("the browser's answer has no value")]
    NoValue,
    #[error("the answer names no element")]
    NoElement,
    #[error("no free port on loopback: {0}")]
    Port(std::io::Error),
    #[error("{0}")]
    Stalled(#[from] Stalled),
    #[error("a screenshot cannot be kept: {0}")]
    Keep(std::io::Error),
    #[error("the browser's screenshot is not base64: {0}")]
    Screenshot(base64::DecodeError),
    #[error("a hostname is needed to share this container's network and none is set")]
    NoHostname,
}

/// A Firefox the scenario drives. The container stops when this value is dropped.
pub struct Browser {
    _container: ContainerAsync<GenericImage>,
    client: reqwest::Client,
    base: String,
    session: String,
}

fn capabilities(accept_insecure_certs: bool) -> Value {
    let wanted = if accept_insecure_certs {
        json!({"browserName": "firefox", "acceptInsecureCerts": true})
    } else {
        json!({"browserName": "firefox"})
    };
    json!({"capabilities": {"alwaysMatch": wanted}})
}

fn value_of(answer: &Value) -> Result<Value, BrowserError> {
    let value = answer.get("value").ok_or(BrowserError::NoValue)?;
    if let Some(error) = value.get("error").and_then(Value::as_str) {
        let message = value.get("message").and_then(Value::as_str).unwrap_or("");
        return Err(BrowserError::Refused(format!("{error}: {message}")));
    }
    Ok(value.clone())
}

fn element_id(value: &Value) -> Result<String, BrowserError> {
    value
        .get(ELEMENT_KEY)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or(BrowserError::NoElement)
}

fn matches_script(selector: &str) -> String {
    format!(
        "return document.querySelectorAll({}).length;",
        Value::String(selector.to_owned())
    )
}

/// The ports the browser's `WebDriver` and event bus are given: below Linux's ephemeral range (32768 to 60999, which
/// every port-0 bind of a node, a container or a test draws from), so that no other process of the shared network
/// namespace can be handed one between the probe and Selenium's own bind. The browser tests run one at a time (the
/// `browser` test group), so none of them takes another's.
const FIXED_PORTS: std::ops::Range<u16> = 20_000..30_000;

/// `count` distinct ports of [`FIXED_PORTS`] that nothing listens on, from a start of this process's own so that
/// two runs in a row do not begin at the same port.
fn browser_ports(count: usize) -> Result<Vec<u16>, BrowserError> {
    let span = FIXED_PORTS.len();
    let start = usize::try_from(std::process::id()).unwrap_or(0) % span;
    let mut found = Vec::new();
    for offset in 0..span {
        let candidate = FIXED_PORTS.start + u16::try_from((start + offset * 7) % span).unwrap_or(0);
        if found.contains(&candidate) {
            continue;
        }
        if std::net::TcpListener::bind(("127.0.0.1", candidate)).is_ok() {
            found.push(candidate);
            if found.len() == count {
                return Ok(found);
            }
        }
    }
    Err(BrowserError::Port(std::io::Error::new(
        std::io::ErrorKind::AddrInUse,
        "no free port below the ephemeral range",
    )))
}

impl Browser {
    /// Starts Firefox on its own ports in this test's network namespace and opens a session.
    pub async fn start() -> Result<Self, BrowserError> {
        Self::start_with(false).await
    }

    /// As [`Browser::start`], for a browser that accepts the certificate of a page that has made itself one.
    pub async fn start_accepting_insecure_certs() -> Result<Self, BrowserError> {
        Self::start_with(true).await
    }

    async fn start_with(accept_insecure_certs: bool) -> Result<Self, BrowserError> {
        let network = match std::env::var(NETWORK_ENV).ok().as_deref() {
            Some("host") => "host".to_owned(),
            _other => format!(
                "container:{}",
                std::env::var("HOSTNAME").map_err(|_missing| BrowserError::NoHostname)?
            ),
        };
        let ports = browser_ports(3)?;
        let (port, publish, subscribe) = match ports.as_slice() {
            [port, publish, subscribe] => (*port, *publish, *subscribe),
            _other => return Err(BrowserError::NoValue),
        };
        let options = format!(
            "--port {port} --host 127.0.0.1 --publish-events tcp://127.0.0.1:{publish} --subscribe-events tcp://127.0.0.1:{subscribe}"
        );
        let container = GenericImage::new(IMAGE, TAG)
            .with_wait_for(WaitFor::message_on_stdout("Started Selenium Standalone"))
            .with_host_config_modifier(move |host| {
                host.network_mode = Some(network.clone());
                host.publish_all_ports = Some(false);
                host.port_bindings = None;
            })
            .with_env_var("SE_OPTS", options)
            .with_env_var("SE_START_VNC", "false")
            .with_env_var("SE_NODE_OVERRIDE_MAX_SESSIONS", "true")
            .with_shm_size(SHARED_MEMORY)
            .with_container_name(crate::container_name::unique("firefox"))
            .with_startup_timeout(Duration::from_secs(180))
            .start()
            .await?;
        let client = reqwest::Client::builder()
            .timeout(COMMAND_TIMEOUT)
            .build()?;
        let base = format!("http://127.0.0.1:{port}");
        let ready = until("the browser's WebDriver ready", GRACE * 6, || async {
            let answer = client.get(format!("{base}/status")).send().await.ok()?;
            let body: Value = answer.json().await.ok()?;
            body.pointer("/value/ready")?
                .as_bool()
                .filter(|ready| *ready)
        })
        .await;
        ready?;
        let answer: Value = client
            .post(format!("{base}/session"))
            .json(&capabilities(accept_insecure_certs))
            .send()
            .await?
            .json()
            .await?;
        let session = value_of(&answer)?
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or(BrowserError::NoValue)?;
        let browser = Self {
            _container: container,
            client,
            base,
            session,
        };
        browser
            .command(
                "POST",
                "/window/rect",
                Some(json!({"width": 1440, "height": 1000})),
            )
            .await?;
        Ok(browser)
    }

    async fn command(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, BrowserError> {
        let url = format!("{}/session/{}{path}", self.base, self.session);
        let request = match method {
            "GET" => self.client.get(url),
            "DELETE" => self.client.delete(url),
            _post => self
                .client
                .post(url)
                .json(&body.unwrap_or_else(|| json!({}))),
        };
        let answer: Value = request.send().await?.json().await?;
        value_of(&answer)
    }

    pub async fn goto(&self, url: &str) -> Result<(), BrowserError> {
        self.command("POST", "/url", Some(json!({"url": url})))
            .await?;
        Ok(())
    }

    pub async fn current_url(&self) -> Result<String, BrowserError> {
        Ok(self
            .command("GET", "/url", None)
            .await?
            .as_str()
            .unwrap_or("")
            .to_owned())
    }

    pub async fn source(&self) -> Result<String, BrowserError> {
        Ok(self
            .command("GET", "/source", None)
            .await?
            .as_str()
            .unwrap_or("")
            .to_owned())
    }

    /// Runs `script` in the page, as `WebDriver`'s Execute Script does, and gives what it returns.
    pub async fn run(&self, script: &str, args: Vec<Value>) -> Result<Value, BrowserError> {
        self.command(
            "POST",
            "/execute/sync",
            Some(json!({"script": script, "args": args})),
        )
        .await
    }

    /// How many elements match the selector now.
    pub async fn count(&self, selector: &str) -> Result<u64, BrowserError> {
        Ok(self
            .run(&matches_script(selector), Vec::new())
            .await?
            .as_u64()
            .unwrap_or(0))
    }

    /// The text the first element that matches the selector shows, or none.
    pub async fn text(&self, selector: &str) -> Result<Option<String>, BrowserError> {
        let script = format!(
            "const e = document.querySelector({}); return e ? e.textContent : null;",
            Value::String(selector.to_owned())
        );
        Ok(self
            .run(&script, Vec::new())
            .await?
            .as_str()
            .map(str::to_owned))
    }

    async fn element(&self, selector: &str) -> Result<String, BrowserError> {
        let found = self
            .command(
                "POST",
                "/element",
                Some(json!({"using": "css selector", "value": selector})),
            )
            .await?;
        element_id(&found)
    }

    /// Clicks the first element that matches the selector, as a person's pointer does.
    pub async fn click(&self, selector: &str) -> Result<(), BrowserError> {
        let element = self.element(selector).await?;
        self.command("POST", &format!("/element/{element}/click"), None)
            .await?;
        Ok(())
    }

    /// Types `text` into the first element that matches the selector, as a person's keyboard does.
    pub async fn type_into(&self, selector: &str, text: &str) -> Result<(), BrowserError> {
        let element = self.element(selector).await?;
        self.command(
            "POST",
            &format!("/element/{element}/value"),
            Some(json!({"text": text})),
        )
        .await?;
        Ok(())
    }

    /// Presses Tab and gives the selector-less description of what has focus: its tag, its id and its text.
    pub async fn press_tab(&self) -> Result<(), BrowserError> {
        let actions = json!({"actions": [{"type": "key", "id": "keyboard", "actions": [
            {"type": "keyDown", "value": "\u{e004}"}, {"type": "keyUp", "value": "\u{e004}"}]}]});
        self.command("POST", "/actions", Some(actions)).await?;
        Ok(())
    }

    /// Injects `axe_core` (the source of axe-core, which a test holds: it is not compiled into this library) and runs
    /// it over the page as it is now, giving the violations it finds, each told by its rule.
    pub async fn axe(&self, axe_core: &str) -> Result<Vec<String>, BrowserError> {
        Ok(self.axe_report(axe_core).await?.violations)
    }

    /// As [`Browser::axe`], with the rules axe could not decide for the page (`incomplete`) as well, which a
    /// person has to look at.
    pub async fn axe_report(&self, axe_core: &str) -> Result<AxeReport, BrowserError> {
        self.run(axe_core, Vec::new()).await?;
        let found = self
            .command(
                "POST",
                "/execute/async",
                Some(json!({"script": axe_run_script(), "args": []})),
            )
            .await?;
        if let Some(failed) = found.get("failed") {
            return Err(BrowserError::Refused(format!(
                "axe could not run: {failed}"
            )));
        }
        Ok(AxeReport {
            violations: violations_of(found.get("violations").unwrap_or(&Value::Null)),
            incomplete: violations_of(found.get("incomplete").unwrap_or(&Value::Null)),
        })
    }

    /// Presses Enter on what has focus.
    pub async fn press_enter(&self) -> Result<(), BrowserError> {
        let actions = json!({"actions": [{"type": "key", "id": "keyboard", "actions": [
            {"type": "keyDown", "value": "\u{e007}"}, {"type": "keyUp", "value": "\u{e007}"}]}]});
        self.command("POST", "/actions", Some(actions)).await?;
        Ok(())
    }

    /// Presses Escape, which closes a popover or a dialog that is open.
    pub async fn press_escape(&self) -> Result<(), BrowserError> {
        let actions = json!({"actions": [{"type": "key", "id": "keyboard", "actions": [
            {"type": "keyDown", "value": "\u{e00c}"}, {"type": "keyUp", "value": "\u{e00c}"}]}]});
        self.command("POST", "/actions", Some(actions)).await?;
        Ok(())
    }

    /// Forgets every cookie of the page, which is how a person leaves the browser.
    pub async fn forget_cookies(&self) -> Result<(), BrowserError> {
        self.command("DELETE", "/cookie", None).await?;
        Ok(())
    }

    /// The cookies of the page as the browser keeps them, which includes those a script cannot read.
    pub async fn cookies(&self) -> Result<Vec<Value>, BrowserError> {
        Ok(self
            .command("GET", "/cookie", None)
            .await?
            .as_array()
            .cloned()
            .unwrap_or_default())
    }

    /// Waits until `script` returns something true, looking again every poll, within `within`.
    pub async fn until_true(
        &self,
        what: &'static str,
        within: Duration,
        script: &str,
    ) -> Result<(), BrowserError> {
        until(what, within, || async {
            self.run(script, Vec::new())
                .await
                .ok()?
                .as_bool()
                .filter(|held| *held)
        })
        .await?;
        Ok(())
    }

    /// What went wrong in the page since it loaded: a script error, a rejected promise, a violation of the
    /// content security policy.
    pub async fn problems(&self) -> Result<Vec<String>, BrowserError> {
        let found = self
            .run("return window.__ostrelProblems || null;", Vec::new())
            .await?;
        let items = found.as_array().map_or(&[][..], Vec::as_slice);
        Ok(items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect())
    }

    /// Shows the page in the theme asked: the document's `color-scheme`, which the page's own toggle sets too,
    /// and returns once the colours have finished their transition, so that a screenshot shows the theme and not
    /// the way to it.
    pub async fn theme(&self, dark: bool) -> Result<(), BrowserError> {
        let scheme = if dark { "dark" } else { "light" };
        self.run(
            "document.querySelector('meta[name=\"color-scheme\"]').content = arguments[0];",
            vec![json!(scheme)],
        )
        .await?;
        self.until_true(
            "the colours settled",
            GRACE,
            "return document.getAnimations().filter(a => a instanceof CSSTransition).length === 0;",
        )
        .await?;
        self.painted().await
    }

    /// Returns once the browser has painted two frames since this was asked, which is what a screenshot of a
    /// page that has just changed needs to show the change.
    pub async fn painted(&self) -> Result<(), BrowserError> {
        self.command(
            "POST",
            "/execute/async",
            Some(json!({
                "script": "const done = arguments[arguments.length - 1]; requestAnimationFrame(() => requestAnimationFrame(() => done(true)));",
                "args": [],
            })),
        )
        .await?;
        Ok(())
    }

    /// Writes a PNG of the page to `path`.
    pub async fn screenshot(&self, path: &Path) -> Result<(), BrowserError> {
        self.painted().await?;
        let shot = self.command("GET", "/screenshot", None).await?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(shot.as_str().unwrap_or(""))
            .map_err(BrowserError::Screenshot)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(BrowserError::Keep)?;
        }
        std::fs::write(path, bytes).map_err(BrowserError::Keep)
    }
}

#[cfg(test)]
#[path = "browser_test.rs"]
mod browser_test;
