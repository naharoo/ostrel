# axe-core, vendored for the accessibility checks of the UI's browser scenarios

`axe.min.js` is the file `axe-core` 4.14.1 publishes, byte for byte, from the npm tarball
`https://registry.npmjs.org/axe-core/-/axe-core-4.14.1.tgz` (npm integrity
`sha512-FHfa+lmNjQZfJz1q8wKqIDwC6DExcHt/pkjNQb09a3NPjCKg2rhu5qb2S4r76ASyFNNtuFooJpZe37OgudVGtQ==`).

| | |
|---|---|
| Version | 4.14.1 |
| sha256 of `axe.min.js` | `29348999450cdf2849a8e70b7912fc2da85a849da39c0d0d5394f51d4a9ed95c` |
| Licence | MPL-2.0, in `LICENSE` beside it (the file is not modified, so the licence's terms for the Covered Software are met by keeping it whole) |

The scenarios inject it into a page through WebDriver (`Browser::axe`), so it never reaches the product: nothing
under `ostrel-control` or the binary embeds it. `ostrel_e2e::browser::axe_test` fails when the file's digest is not
the one above, so a change of the file is a change of this record. To upgrade, download the new tarball, replace
both files, and write the new version, integrity and digest here and in the test.
