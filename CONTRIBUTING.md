# Contributing to MidgardCP

Thanks for helping! Bug reports, fixes, translations and features are all welcome.

## Before you start

- **Bugs:** open an issue with the version, your setup (Docker/Easypanel, rAthena revision, Pre-Renewal or Renewal)
  and the steps to reproduce. Security problems go through [SECURITY.md](SECURITY.md), never a public issue.
- **Features:** open an issue first so we can agree on the approach. Larger features usually become an optional
  module (off by default).
- The design documents in [`docs/`](docs) are in German. Code, comments, commit messages and issues are in English;
  German is fine in issues too.

## Ground rules

- **Never change rAthena's schema.** MidgardCP reads rAthena tables as they are and writes only the columns listed in
  `companion/sql/grants.sql` (docs/02). New write access needs a grant, a reason and a test.
- **Optional features are modules** behind a flag, off by default. A server without them must not see any trace.
- **No game data** (sprites, item names, maps) in the repository; it comes from the operator's client or rAthena.
- **Licenses:** new dependencies must pass `cargo deny check` (permissive licenses only) and be listed in
  [THIRD-PARTY.md](THIRD-PARTY.md) when they ship in the image.
- **Both languages:** every new UI text goes into `frontend/src/i18n/de.json` and `en.json`.

## Making a change

Set up the dev environment as described in the [README](README.md#development-macoslinux). Then:

1. Write or extend tests for what you change: HTTP tests in `crates/midgard-server/src/api/tests_http.rs`, unit
   tests next to the code, Vitest for frontend logic. A test for a fix should fail without the fix; please try it
   (break the code on purpose, watch the test fail, restore).
2. After API changes: `MIDGARD_UPDATE_OPENAPI=1 cargo test committed_openapi && pnpm --dir frontend gen:api`.
3. Run the checks from the README (tests, `cargo fmt`, `clippy -D warnings`, `cargo deny`, frontend lint/test/
   `check:api`). CI runs the same, plus the end-to-end test.
4. Update the docs that describe the behavior (`docs/`, `docker/midgard.example.toml`) and add a line to
   `CHANGELOG.md` under **Unreleased**.
5. Open a pull request with what changed and how you verified it (for UI changes, a screenshot).

## License of contributions

MidgardCP is dual-licensed under MIT or Apache-2.0. Unless you state otherwise, any contribution you submit is
licensed under both, as defined in the Apache-2.0 license, without additional terms or conditions.
