# 0607. The browser tests drive a Firefox container that shares the test's network namespace over a WebDriver client of the e2e crate, not over thirtyfour

- Status: Accepted
- Date: 2026-12-17

## Context

Decision 21 chose `thirtyfour` against a Selenium standalone Firefox started by `testcontainers`. `thirtyfour` is not in the workspace, and the brief allows no dependency beyond askama, rmcp and the vendored htmx file. The e2e crate already speaks HTTP (`reqwest`) and starts containers (`testcontainers`).

## Decision

`ostrel_e2e::browser` starts `selenium/standalone-firefox` with the network namespace of the test's own container (`network_mode: container:<hostname>`), so that Firefox reaches a node and an issuer that bind loopback as a person on that machine would, and speaks the W3C WebDriver protocol to it: a session, navigation, element lookup and click, typing, key actions, Execute Script, cookies and screenshots. The product script records script errors, rejections and Content-Security-Policy violations in `window.__ostrelProblems`, which a test reads after each page, since the classic protocol exposes no console. The scenarios take the browser's ports one at a time, so they run with `--test-threads 1` (the filter `m7_ui`). `axe-core` stays the test's to inject, in the stage that checks accessibility.

## Consequences

No new dependency; a thin client to maintain instead of `thirtyfour`'s. The console itself is not read, only what the page reports of itself. The test image is pulled once on a machine that has none.

## Amendment (round F2)

- The image is pinned by digest (`selenium/standalone-firefox@sha256:d421ca0b…`, Firefox 162), not `latest`: it is pulled once and what a browser test finds changes only with a change in `browser.rs`.
- The scenarios that drive a browser run one at a time: `.config/nextest.toml` puts them in a test group of one thread, whatever `--test-threads` the recipe gives the rest.
- The browser joins the network namespace of the container the tests run in (`HOSTNAME`), or the host's where `OSTREL_E2E_BROWSER_NETWORK=host`, which the CI job sets since its runner runs the tests outside a container. Screenshots go under `target/` unless `OSTREL_SCREENSHOTS` names a directory.

## Amendment (round F4)

The three ports the browser's Selenium is given (WebDriver, event-bus publish and subscribe) are not asked of the kernel with a bind to port 0, which left a window between the probe and Selenium's own bind in which any other process of the shared network namespace could be handed the same port (observed: the ZeroMQ bus died with `Address already in use`). They are taken from 20000 to 29999, probed free with a bind, and so lie below Linux's ephemeral range (32768 to 60999, read from `/proc/sys/net/ipv4/ip_local_port_range` of the build container and the default of the hosted runners), which is where every port-0 bind of a node, a container or a test is drawn from; the browser tests run one at a time (the `browser` test group), so none takes another's. Both network modes, the container's namespace and the host's (`OSTREL_E2E_BROWSER_NETWORK=host`), use the same allocation.
