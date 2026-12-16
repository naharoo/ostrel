# The UI reference: prototype 05 "Product" in the theme "Harbor"

A **static prototype** of the UI the control port serves at `/ui/` ([spec §29.2](../../spec/29-control-plane.md)),
kept as the reference the UI is built and reviewed against ([M7](../../milestones/M7.md), work package 7b). It is
not the product: no page here talks to a node, the data is a fixed sample cluster ([`data.md`](data.md)), and the
script fakes what the server will render.

The maintainer chose it on 2026-12-16 from five design directions (01 Console, 02 Editorial, 03 Terminal,
04 Dashboard, 05 Product) and, for 05, from three colour themes besides the original (Harbor, Lagoon, Graphite).
Only the chosen variant is kept here.

## Opening it

Open `index.html` (the Overview) in a browser. Everything works from `file://`: no server, no network, no build,
system fonts only. Every page links the others; `signin.html` is the sign-in page.

- **Theme**: follows the system; the sun/moon button switches to the other theme (kept in this browser only).
- **Role preview**: the account menu (bottom left) switches between viewer, operator and admin, to show what each
  may do. A prototype aid, not a product feature: the product renders each page on the server for the role of the
  signed-in person.
- **Live refresh**: pages htmx will poll show "updated n s ago" and a Pause button.
- **Actions**: Cancel call, Cancel matching, Remove registration and Delete contract open a confirmation dialog
  whose answer is canned.

The 19 pages: `index.html` (Overview), `calls.html`, `calls-empty.html`, `call.html` (a running call),
`call-done.html` (a completed call, payload reveal), `ops.html`, `op.html` (effective policy with source layers),
`registrations.html`, `contracts.html`, `contract.html` (revisions, `.proto`), `contract-diff.html`,
`contract-check.html`, `dedup.html`, `clients.html`, `nodes.html` (with Listeners), `config.html`, `audit.html`,
`error.html` (Backend unavailable), `signin.html`.

## Rebuilding it

The pages, `styles.css` and `app.js` are generated; edit the sources in `_generator/`, never the output.

```sh
python3 -B _generator/build.py        # writes the 19 pages, styles.css and app.js here
python3 -B _generator/contrast.py     # every text and UI colour pair meets WCAG AA in both themes
```

Python 3, standard library only (`-B` keeps `__pycache__` out of the tree). To change a colour of the theme, edit
its pair in `_generator/themes/make_themes.py`, run that file (it writes `themes/harbor.css`), then the two
commands above.

| Source | Holds |
|---|---|
| `_generator/build.py` | writes the pages of the one variant kept |
| `_generator/protos.py` | the shell (side rail, top line, account menu) and the Overview of 05 Product |
| `_generator/components.py` | every other page body, the navigation and the shared components |
| `_generator/data.py` | the sample cluster |
| `_generator/shared.py` | the document head and the icon sprite |
| `_generator/css/05-product.css` | 05's design tokens (type, space, shape) and its character rules |
| `_generator/base.css` | the structure every page shares, inserted into `styles.css` between the two |
| `_generator/themes/harbor.css`, `make_themes.py` | the colour tokens of Harbor |
| `_generator/contrast.py`, `tokens.py` | the contrast check |
| `app.js` (copied as is) | theme switch, role preview, dialogs, the fake refresh |

Trimmed from the generator that made all five directions: the other four directions' shells and stylesheets, the
other themes, and the gallery. Two edits change the output: the account menu's link "All prototypes", which
pointed outside this folder, is gone; and the sign-in page is corrected to what the spec says (below).

## The theme

`styles.css` begins with its tokens; the product stylesheet takes them as its custom properties.

| Group | Tokens |
|---|---|
| Type | `--font-ui`, `--font-display`, `--font-mono`, `--font-stat`, `--fs-*`, `--fw-*`, `--track-head` |
| Space and shape | `--sp-1` … `--sp-8`, `--radius-sm`, `--radius`, `--radius-lg`, `--radius-badge`, `--control-h`, `--cell-py`, `--cell-px`, `--panel-py`, `--panel-px`, `--rail-w` |
| Surfaces and text | `--bg`, `--surface`, `--surface-2`, `--rail-bg`, `--text`, `--text-muted`, `--text-disabled`, `--border`, `--border-strong`, `--control-border`, `--row-line`, `--row-hover`, `--row-cursor`, `--table-head-bg` |
| Accent | `--accent` (`#3d4fd0` light, `#8e9cff` dark), `--accent-hover`, `--accent-soft`, `--on-accent`, `--link`, `--link-hover`, `--focus`, `--selection` |
| Depth and chrome | `--toast-bg`, `--toast-text`, `--code-bg`, `--bar-track`, `--on-solid`, `--shadow`, `--shadow-pop`, `--accent-glow`, `--brand-glow`, `--avatar-bg` |
| States | `--ok-*`, `--warn-*`, `--bad-*`, `--info-*` (each `-text`, `-bg`, `-line`, `-solid`), `--bad-solid-hover`, `--on-bad` |
| Policy layers | `--ly-builtin`, `--ly-cluster`, `--ly-service`, `--ly-op`, `--ly-group` |

Every colour is a `light-dark(<light>, <dark>)` pair: cool slate neutrals and an indigo accent; info is sky blue
so it never reads as the accent.

## What will not be built as shown

The plan ([M7](../../milestones/M7.md), "What the prototype shows that the product will not, or not as shown")
holds the full list. In short:

- **No trends, sparklines or rates over time**: the Overview's Traffic chart, the "+46 in a minute" notes, the
  per-node calls-per-second sparklines and column, and the "Last minute" column of Registrations are not built.
  The Admin API answers current values only; trends are Prometheus's.
- **Node names** such as `ostrel-0` are not known to the Admin API: the product shows the node id.
- **The request of a completed call cannot be revealed**: a request payload is deleted when its call ends
  (spec §27.5). Only the result of a completed call can be.
- **The role preview, the canned dialog answers, the canned check result and the fake refresh** are prototype
  devices.
- **Broadcast and streaming calls** have detail pages in the product that this prototype does not show; they are
  designed in this style while the UI is built.
- **The sign-in page** here is already corrected: one button that starts the OIDC sign-in with the issuer the
  config names, and no token field, since spec §25.4 makes the UI's session a cookie from the authorization code
  flow. The prototype first offered a pasted token as well, and showed the node and version to anyone.
