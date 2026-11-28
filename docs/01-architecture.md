# 01 – Architektur

## 1. Überblick

```
                    ┌──────────────────────────── midgardcp (eine Binary) ────────────────────────────┐
 Browser (SPA) ───► │ Axum-Router                                                                    │
 Patcher / Bots ──► │  ├─ /api/v1/*        REST (JSON), OpenAPI 3.1 (utoipa)                         │
 Vote-Seiten ─────► │  ├─ /api/v1/ws       WebSocket (Status, Online-Zahl, Admin-Ereignisse)         │
 Stripe/PayPal ───► │  ├─ /hooks/*         Webhooks (Signaturprüfung je Anbieter)                    │
                    │  ├─ /assets/*        Icons, Sprites, Karten, Vorschauen (Store, ETag, immutable) │
                    │  ├─ /healthz /readyz /metrics                                                  │
                    │  └─ /*               eingebettete SPA (rust-embed, vorkomprimiert br/gzip)     │
                    │                                                                                 │
                    │ Dienste: Auth · Accounts · Realms · Escrow · CMS · Tickets · Vote · Shop · …    │
                    │ Scheduler (Tokio, Postgres-Advisory-Lock) · Asset-Pipeline · YAML-Cache         │
                    └───────┬───────────────────────────────┬───────────────────────────┬────────────┘
                            │ SQLx (Postgres)               │ SQLx (MySQL) je Realm      │ object_store
                    ┌───────▼────────┐            ┌─────────▼──────────┐        ┌───────▼────────┐
                    │ midgard_cp     │            │ Realm 1 MariaDB    │        │ /data/assets   │
                    │ PostgreSQL 17  │            │ Realm 2 MariaDB …  │        │ oder S3 / R2   │
                    └────────────────┘            └────────────────────┘        └────────────────┘
```

**[Entscheidung]** Ein Prozess, horizontal skalierbar: Zustand liegt in Postgres (Sessions, Jobs, Locks), nicht im RAM.
Caches (YAML-DB, Rankings) sind pro Prozess und werden aus Postgres/Dateien neu aufgebaut.

## 2. Monorepo

```
MidgardCP/
├─ Cargo.toml                 Workspace (edition 2024, resolver 3), gemeinsame Versionen
├─ rust-toolchain.toml        stable + rustfmt, clippy
├─ deny.toml                  Lizenzen/Advisories (wie RustyGRF)
├─ crates/
│  ├─ midgard-core/           Domänentypen (RealmId, AccountId, ItemSpec …), Fehler, Konfiguration, Feature-Flags
│  ├─ midgard-store/          Postgres: Migrationen (sqlx migrate), Repositories für CP-Daten
│  ├─ midgard-rathena/        MariaDB je Realm: Schema-Erkennung, Lese-Modelle, aufgezählte Schreib-Operationen,
│  │                          Passwort-Schemata, Online-Prüfung, Zustellung (RODEX/Lager/Inventar), Cash-Points
│  ├─ midgard-yaml/           rAthena-YAML-Loader (Item, Mob, Skill-Namen, Castle, Job-Stats …), Import-Overlay,
│  │                          Drop-Berechnung, Conf-Parser (rates, drops, battle)
│  │   (M1 umgesetzt: core, store, rathena, yaml, server; die folgenden kommen mit ihren Meilensteinen)
│  ├─ midgard-assets/         Store (lokal/S3), WebP, Sprite-Atlas, ZIP-Import; Feature `rustygrf` → GRF-Import,
│  │                          Paperdoll-Renderer
│  ├─ midgard-jobs/           Scheduler, Job-Registry, Advisory-Locks, Retry/Backoff
│  ├─ midgard-integrations/   Features: `discord`, `odinguard`, `patcher`, `stripe`, `paypal`, `btcpay`, `vote`
│  └─ midgard-server/         Binary `midgardcp`: CLI (clap), Axum-Router, Handler, Middleware, SPA-Einbettung
├─ frontend/                  React 19 + Vite + TS + Tailwind v4 + shadcn/ui (pnpm)
│  ├─ src/app/                Router (TanStack Router, dateibasiert), Layouts, Realm-Kontext
│  ├─ src/features/           auth, account, characters, rankings, database, inbox, cms, tickets, admin …
│  ├─ src/components/ui/      shadcn-Komponenten (kopiert, eigenes Eigentum)
│  ├─ src/theme/              Token-Schema, Default-Theme, Live-Editor
│  ├─ src/api/                aus OpenAPI generierter, typisierter Client (openapi-typescript + openapi-fetch)
│  └─ src/i18n/               de, en (i18next), weitere per Community
├─ themes/                    Presets (JSON, nur Tokens + Logo/Banner-Verweise)
├─ companion/                 rAthena-Begleitdateien: SQL für `midgardcp_receipt`, Grants-Vorlage,
│                             Gutschein-Items (`item_db` Import-Vorlage für Cash-Points per RODEX)
├─ docker/
│  ├─ Dockerfile              Multi-Stage: frontend-build → cargo-chef → build → distroless/static
│  ├─ docker-compose.yml      midgardcp + postgres (+ optional Test-MariaDB)
│  ├─ docker-compose.dev.yml  Postgres, MariaDB mit rAthena-Schema + Testdaten, Mailpit
│  └─ easypanel/              docker-compose.easypanel.yml + README (Netz zu den Realm-Stacks)
├─ config/midgard.example.toml
├─ tests/                     E2E (Playwright), Schema-Fixtures je rAthena-Stand, Lasttests
└─ docs/
```

Begründung der Crate-Grenzen: `midgard-rathena` und `midgard-yaml` sind ohne Web-Stack testbar und könnten später von
RustyGRF/OdinGuard-Studio oder einem MCP-Server genutzt werden. `midgard-assets` kapselt die optionale RustyGRF-
Abhängigkeit, damit der Standard-Build sie nicht braucht.

## 3. Laufzeit und Konfiguration

- **Konfiguration:** `midgard.toml` (Pfad per `MIDGARD_CONFIG`) + Umgebungsvariablen `MIDGARD__SECTION__KEY`
  (figment). Geheimnisse bevorzugt über Env oder `*_FILE` (Docker-Secrets). Realms können zusätzlich im Admin-UI
  angelegt werden; DB-Passwörter dort werden mit dem Master-Key (`MIDGARD_SECRET_KEY`, 32 Byte) per
  XChaCha20-Poly1305 verschlüsselt in Postgres gespeichert.
- **CLI (`midgardcp`):**
  - `serve` – Standard im Container
  - `migrate` – Postgres-Migrationen (laufen bei `serve` automatisch, abschaltbar)
  - `setup-token` – neues Einmal-Token ausgeben (nur solange kein Admin existiert, oder mit `--force` lokal)
  - `realm probe <id>` – Schema-Erkennung, Fähigkeiten, Rechte prüfen (JSON-Ausgabe)
  - `yaml check <realm>` – rAthena-YAML laden, Fehler/Statistik
  - `assets import --zip … | --client <ordner>` – Asset-Import (letzteres mit Feature `rustygrf`)
  - `user reset-2fa <email>`, `admin create` – Notfallwerkzeuge (nur lokal im Container)
- **Logging:** `tracing` mit JSON-Ausgabe in Produktion, Request-IDs, keine Passwörter/Tokens in Logs (Redaction-Layer).
- **Health:** `/healthz` (Prozess lebt), `/readyz` (Postgres erreichbar; Realms werden einzeln gemeldet, ein toter Realm
  macht den Dienst nicht „unready“), optional `/metrics` (Prometheus, per Token oder internem Port).

## 4. Datenflüsse (Beispiele)

1. **Ranking-Seite:** SPA → `GET /api/v1/realms/{r}/rankings/base?page=1` → Cache-Treffer (vom Job alle 5 min aus der
   Realm-DB gebaut, GMs ausgefiltert) → JSON mit Charakter-Lookhash → Vorschaubild über `/assets/preview/{hash}.webp`.
2. **Zustellung:** Spieler wählt Inbox-Eintrag, Realm, Char → `POST /api/v1/me/inbox/{id}/claim` → bedingter Postgres-
   Anspruch (`pending → delivering`, Zustell-ID, Lease) → InnoDB-Transaktion schreibt Beleg + `mail` +
   `mail_attachments` → Postgres `in_game` → Audit; Verfolgungs-Job setzt `received` oder ruft vor Ablauf zurück
   (siehe [02 §5](02-rathena-integration.md)).
3. **Vote:** Vote-Seite ruft `/hooks/vote/{site}` (Postback, IP-/Secret-Prüfung) → Gutschrift Vote-Punkte in Postgres →
   Belohnung landet in der Inbox.

## 5. Technologieauswahl (zu bestätigen in M0 mit context7/docs.rs)

| Bereich | Wahl | Alternative / Hinweis |
|---|---|---|
| HTTP | `axum` 0.8, `tower-http` (Compression, Trace, CORS, Timeout, Limit) | – |
| DB | `sqlx` **0.9** (postgres, mysql, runtime-tokio, tls-rustls-ring-webpki, migrate, uuid, time) | 0.9: `query()` nimmt `SqlSafeStr` (Laufzeit-SQL nur mit `AssertSqlSafe`). Vorerst keine `query!`-Makros (kein `DATABASE_URL` beim Bauen); Datumstypen mit `time`, nicht `chrono` (RUSTSEC-2026-0543: ungepflegt) |
| Sessions | eigene Tabelle `session` (Token-Hash, Rotation, Ablauf) | `tower-sessions` + sqlx-Store prüfen |
| Passwörter | `argon2` (Argon2id, OWASP-Parameter) | – |
| 2FA | `totp-rs`; Passkeys mit eigener Prüfung auf `ring` (`webauthn-rs` ist MPL-2.0) | – |
| OAuth | `oauth2` (Discord) | – |
| Mail | `lettre` (SMTP), Vorlagen mit `minijinja` | – |
| YAML | **`serde-saphyr` 2.2** [Entscheidung 2026-11-25] | aktiv gepflegt; `serde_yaml_ng` seit 2024 still. Budget auf 10 M Knoten angehoben (Standard 250 k reicht für `item_db_equip.yml` nicht), Dateien > 64 MiB abgelehnt; doppelte Schlüssel: **erster gewinnt** wie bei rapidyaml in rAthena |
| Bilder | `image` (PNG/WebP lossless), `webp` nur falls verlustbehaftet nötig | Atlas: einfacher Shelf-Packer selbst |
| Objektspeicher | Volume; optional Spiegel in S3/R2 mit eigenem SigV4-Client (`src/s3.rs`) | `object_store` (zweiter HTTP-Stack für zwei Anfragearten) |
| Scheduler | eigener, `cron`-Parser + Postgres-Advisory-Lock | `tokio-cron-scheduler` |
| OpenAPI | `utoipa` + `utoipa-axum` → `openapi.json` → TS-Client | – |
| Krypto | `chacha20poly1305`, `ed25519-dalek` (Patcher-Signaturen), `blake2`/`sha2` | – |
| Rate-Limit | `governor` (pro IP/Konto/Route) | – |
| Git-Sync | `gix` | Shell-`git` im Image als Fallback |
| Frontend | React 19, Vite, TS strict, Tailwind v4, shadcn/ui, TanStack Router + Query, react-hook-form + zod, i18next | – |
| Tests | `cargo nextest`, `testcontainers` (Postgres, MariaDB), `insta` (Snapshots), Playwright | – |

## 6. Realm-Modell

```toml
[[realm]]
id = "hr"                      # stabil, in URLs
name = "Example HR"
mode = "renewal"               # renewal | pre-renewal (aus YAML-Pfad/Config erkennbar, hier überschreibbar)
db.url = "mysql://midgard_ro@ragnarok-hr-db:3306/ragnarok"   # Passwort über Env/Secret
db.write_url = "mysql://midgard_rw@…"                         # optional getrennter Schreib-User
db.log_url = "…"               # optional, wenn Log-DB getrennt
password_scheme = "md5"        # plain | md5 | (Erweiterung)
data.source = "git"            # dir | git | upload
data.git = { url = "https://github.com/rathena/rathena", branch = "master", path = "/" }
status = { login = "host:6900", char = "host:6121", map = "host:5121" }
gm_group_min = 2               # ab dieser group_id aus Rankings ausblenden
delivery = ["rodex", "storage"]  # erlaubte Zustellwege
```

Der globale **Realm-Switcher** im Frontend setzt `realm` im URL-Pfad (`/r/hr/rankings`), nicht in einem Cookie – Links
bleiben teilbar und Caching bleibt korrekt.
