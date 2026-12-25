<p align="center">
  <img src="docs/assets/banner.svg" alt="MidgardCP - control panel for rAthena servers" width="100%">
</p>

# MidgardCP

> A modern, free and open-source web control panel for **rAthena** Ragnarok Online servers – a replacement for FluxCP.
> Made by [Chuu](https://github.com/kxdrsrt).

**Version 0.1.0** · Rust (Axum, SQLx, Tokio) + React (Vite, TypeScript, Tailwind v4, shadcn/ui) · PostgreSQL 17 +
your rAthena MariaDB/MySQL · one container · MIT or Apache-2.0 · Pre-Renewal and Renewal

MidgardCP runs as a single binary that serves both the API and the web app. It needs about 50 MiB of RAM with two
realms loaded and works out of the box without any other tool. Integrations with
[RustyGRF](https://github.com/kxdrsrt/RustyGRF), [OdinGuard](https://github.com/kxdrsrt/OdinGuard) and
OpenThorPatcher are optional modules.

> **0.1.0 is the first public release.** It is fully tested (unit, HTTP and browser tests against real rAthena
> databases and a real login server), but young. Back up your rAthena database before you connect any tool that
> writes to it, and please report problems.

## Features

**Accounts and security**
- One master account per player (user name + password): signing up also creates a game account with the same name in every realm as soon as the e-mail address is confirmed; more game accounts can be added. Addresses of throw-away mail services are refused.
- Sign in with e-mail and password, a magic link or e-mail code, Discord (optionally members of your Discord server
  only), Google, Apple or Steam. 2FA with TOTP and recovery codes, passkeys (WebAuthn).
- Both rAthena password modes (plain and `use_MD5_passwords`), chosen per realm; `realm probe` warns when the setting
  does not match the data. Web accounts are separate and use Argon2id.
- One-time setup token in the log instead of an open installer, Argon2id, server-side sessions, CSRF tokens, rate
  limits, re-authentication for sensitive actions, an append-only audit log and strict CSP.
- Never runs migrations on rAthena tables. It reads your schema as it is, and writes only an enumerated list of
  columns with a separate database user ([`companion/sql/grants.sql`](companion/sql/grants.sql)).

**For players**
- Characters with stats, equipment (cards, refines, random options), guild and privacy toggles. Self-service: reset
  position, reset look, swap slots.
- Character pictures with every visible item, turnable in the game's 8 directions, standing, walking or sitting
  (optional [zrenderer](https://github.com/zhad3/zrenderer) sidecar).
- Rankings (base, job, zeny, PvP, MVP, guilds, classes), who is online, WoE castles and times, server status with
  24 h/7 d history.
- Item and monster database read straight from rAthena's YAML (including your imports), with drop rates of each
  realm; vending and buying store search.
- Web inbox for rewards with delivery by RODEX or a courier NPC. It is dupe-safe: a ledger and receipts make sure
  nothing arrives twice, even while the player is online.
- Public profiles (opt-in), news, pages, downloads, German and English, dark and light, themeable.
- Item icons, monster and map pictures come from your own client, never hotlinked. Optionally they are mirrored to
  Cloudflare R2, AWS S3 or MinIO and served from there.

**Optional modules** (all off by default; a non-P2W server shows none of the shop elements)
- Daily attendance, vote for points, seasons with ranking rewards, support tickets with screenshots.
- Item shop with a dressing room: try several items on your own character at once before buying.
- Donations through Stripe, PayPal, BTCPay or NOWPayments, with Discord roles for donor tiers.
- Discord webhooks, launcher page for game patchers, OdinGuard anti-cheat (flags, machine bans), widgets for other
  websites (`<iframe>` status, news and rankings, plus CORS for the public API).

**For staff**
- Account and game account management, bans, IP bans, roles with fine-grained permissions, rAthena log viewer, item
  sending, news/pages editor, theme editor, client asset import (from a client folder or a ZIP), FluxCP import
  (news, pages, credits).
- API keys with scopes and an MCP server for AI assistants (`midgardcp mcp`: status, players, item/monster lookups,
  bans only with write scope).

## Quick start (Docker Compose)

Requirements: Docker with Compose v2, an rAthena server with its MariaDB/MySQL reachable from Docker, a domain with
HTTPS in front (any reverse proxy; Easypanel/Traefik works out of the box), and an SMTP account for mails (or
`log_only = true` to start).

1. **Get the files and configure.**
   ```sh
   git clone https://github.com/kxdrsrt/MidgardCP.git && cd MidgardCP/docker
   cp midgard.example.toml midgard.toml   # edit: public_url, [mail], one [[realm]] per rAthena server
   ```
2. **Prepare each rAthena database** (once, as a database administrator). Put your database name and your own
   passwords into `grants.sql` first:
   ```sh
   mariadb -uroot -p ragnarok < ../companion/sql/grants.sql
   mariadb -uroot -p ragnarok < ../companion/sql/midgardcp_tables.sql
   ```
   For `delivery = "claim"`, install the courier NPC from [`companion/npc`](companion/npc) on your map server.
3. **Let the container reach the database.** Run `docker network create midgard-realms` once; the compose file
   expects it. If rAthena's database runs in Docker, add that network to its service with an alias and use the alias
   as host in `[[realm]] db`. Otherwise use an address the container can reach. Details are in
   [docs/09-deployment.md](docs/09-deployment.md) §0.
4. **Start it** with the ready-made image (amd64 and arm64, signed with cosign):
   ```sh
   export MIDGARD_SECRET_KEY=$(openssl rand -base64 32)   # keep it safe: it seals 2FA secrets and tokens
   export POSTGRES_PASSWORD=$(openssl rand -base64 24)
   export REALM_MAIN_RO_PASSWORD=… REALM_MAIN_RW_PASSWORD=… SMTP_PASSWORD=…
   MIDGARD_IMAGE=ghcr.io/kxdrsrt/midgardcp:0.1 docker compose pull midgardcp
   MIDGARD_IMAGE=ghcr.io/kxdrsrt/midgardcp:0.1 docker compose up -d
   ```
   Keep the variables in a `.env` file next to the compose file (Compose reads it), not in your shell history.
   To build from source instead, use `docker compose up -d --build`. This needs about 1.5 GB of free RAM.
5. **Create the first administrator.**
   ```sh
   docker compose logs midgardcp | grep "SETUP TOKEN"
   ```
   Open `https://<your domain>/setup`, paste the token (valid 24 h, shown once) and set up 2FA. The setup page is
   gone afterwards.
6. **Optional:** import client graphics (Staff → Client assets, or mount your client folder), turn on modules under
   Staff → Website → Modules, start character pictures with `docker compose --profile preview up -d`.

**Easypanel:** see [`docker/easypanel`](docker/easypanel) and [docs/09-deployment.md](docs/09-deployment.md) §3.

**Updates:** `docker compose pull midgardcp && docker compose up -d`. Database migrations run on start; back up
Postgres first (`docker compose exec -T postgres pg_dump -U midgard -Fc midgard_cp > backup.dump`) together with the
`data` volume. See [CHANGELOG.md](CHANGELOG.md) for breaking changes.

## Configuration

Everything is in `midgard.toml` ([commented example](docker/midgard.example.toml)). Every value can also be set by
environment as `MIDGARD__SECTION__KEY` (for example `MIDGARD__FEATURES__SHOP=true`). Secrets are never written in the
file: each `*_env` key names the environment variable that holds them. Modules can also be switched at runtime under
Staff → Website → Modules.

## Documentation

The detailed documentation is in German; the code, comments and this README are in English.

| | |
|---|---|
| [00 Vision](docs/00-vision.md) | principles, non-goals |
| [01 Architecture](docs/01-architecture.md) | crates, runtime, realm model, tech choices |
| [02 rAthena integration](docs/02-rathena-integration.md) | the data contract: reads, enumerated writes, delivery, passwords, YAML |
| [03 Data model](docs/03-data-model.md) | PostgreSQL schema |
| [04 Security](docs/04-security.md) | threat model, auth, sessions, CSRF, secrets, reviews |
| [05 Features](docs/05-features.md) | feature matrix compared with FluxCP |
| [06 Assets](docs/06-assets-and-rendering.md) | client assets, character pictures |
| [07 Ecosystem](docs/07-ecosystem.md) | RustyGRF, OdinGuard, OpenThorPatcher, Discord, widgets, MCP |
| [08 Frontend](docs/08-frontend-and-themes.md) | routes, UX, theme tokens |
| [09 Deployment](docs/09-deployment.md) | Docker, Easypanel, image, CI, backups |
| [10 Roadmap](docs/10-roadmap.md) | milestones and what was verified |
| [11 API](docs/11-api.md) | REST API (OpenAPI at `/api/v1/openapi.json`) |
| [12 Landscape](docs/12-landscape.md) | FluxCP and other panels |
| [13 Tooling](docs/13-tooling-and-workflow.md) | workflow, tests, licensing |

## Development (macOS/Linux)

Needs Rust (stable, see `rust-toolchain.toml`), Node 24 with pnpm, Docker, and an rAthena checkout. The dev
environment expects two rAthena trees next to this repository (`../ro-xAthena-HR`, `../ro-xAthena-M-LR`). Point
`RATHENA_HR`, `RATHENA_MLR` and `RATHENA_DIR` at your own checkouts, or create these folders; CI uses upstream
`rathena/rathena` (`scripts/ci-game-trees.sh`).

```sh
docker compose -f docker/docker-compose.dev.yml up -d   # Postgres 17 + MariaDB with rAthena schemas + Mailpit
pnpm --dir frontend install && pnpm --dir frontend build   # embedded into the binary at build time
cargo run -p midgard-server -- --config config/midgard.dev.toml serve   # http://127.0.0.1:8080, mails at http://127.0.0.1:58025
pnpm --dir frontend dev                                  # optional: Vite on :5173 with the API proxied to :8080
```

Checks (the same as CI):

```sh
MIDGARD_REQUIRE_DB=1 MIDGARD_TEST_MARIADB=mysql://midgard_ro:ro-dev@127.0.0.1:53306 \
  MIDGARD_TEST_MARIADB_RW=mysql://midgard_rw:rw-dev@127.0.0.1:53306 \
  MIDGARD_TEST_MARIADB_ROOT=mysql://root:root-dev@127.0.0.1:53306 \
  MIDGARD_TEST_PG=postgres://midgard:midgard-dev@127.0.0.1:55432/postgres cargo nextest run --workspace
cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo deny check
pnpm --dir frontend lint && pnpm --dir frontend test && pnpm --dir frontend check:api
MIDGARD_UPDATE_OPENAPI=1 cargo test committed_openapi && pnpm --dir frontend gen:api   # after API changes
scripts/e2e.sh   # browser flow up to a real rAthena login server built from RATHENA_DIR (scripts/rathena-image.sh)
scripts/check-companion-npc.sh   # companion/npc/*.txt must load in a real map server
```

See [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request, and [SECURITY.md](SECURITY.md) to report a
vulnerability privately.

## Credits and attribution

MidgardCP is made by **Chuu** ([kxdrsrt](https://github.com/kxdrsrt)).

**Attribution policy of this project:** keep the credit in every fork, rebuild and redistribution: the "Made by Chuu" line (linked to <https://github.com/kxdrsrt>) in the footer of the web app, the launcher page and the e-mails, and the copyright notice with the author's name in `LICENSE-MIT` and `NOTICE`. Please do not remove, hide or rewrite them. 

What the licence itself requires: under MIT you must keep the copyright and licence notice (the author's name is in it); under Apache-2.0 you must keep the notices of the `NOTICE` file as well. A visible credit in the user interface is **not** a condition of either licence. It is this project's policy and request, so a fork that removes it is still within the licence but is not what the author asks for. If you want the credit to be a binding condition for future versions, the licence has to change (for example AGPL-3.0 with an attribution term under its section 7(b)); the versions already published stay under MIT OR Apache-2.0.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. Third-party notices:
[THIRD-PARTY.md](THIRD-PARTY.md).

Ragnarok Online is a trademark of Gravity Co., Ltd. MidgardCP is not affiliated with Gravity and ships no game data:
graphics come from your own client.
