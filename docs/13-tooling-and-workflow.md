# 13 – Werkzeuge, Arbeitsweise, Lizenzen

## 1. Umgebung (Mac, Stand 2026-11-25) [gemessen]

| Werkzeug | Stand |
|---|---|
| Rust | 1.100.0 stable unter `~/.cargo/bin` (nicht im `PATH` der Agent-Shell → `~/.cargo/bin/cargo` oder `PATH` ergänzen); cargo-nextest, cargo-deny vorhanden |
| Node | v26.13.1, npm 11.20 |
| pnpm | 12.23 (global über npm, 2026-11-25) |
| Docker | 29.9.3, Images `mariadb:11` vorhanden; Docker Desktop **6 GiB RAM** (seit 2026-11-26, vorher 2 GiB: die Dev-MariaDB wurde zweimal hart beendet, beim rAthena-Bau und neben weiteren Containern). Dev-Container mit `restart: unless-stopped` |
| Postgres-/MySQL-Client | fehlen lokal → über Docker |

rAthena/Referenz-Fork auf dem Mac bauen: lokal fehlen die MySQL-Header; gebaut wird in Docker (Alpine wie
`deploy/Dockerfile`), **mit `make -j3`** – `-j$(nproc)` sprengt den Docker-Desktop-Speicher und hat einmal die
Dev-MariaDB per OOM beendet (2026-11-25). Vom Mac stammende `obj/`- und `*.a`-Dateien vor dem Bau im Container löschen.

Bauverzeichnis außerhalb des Projekts: `.cargo/config.toml` (nicht im Git) mit `target-dir = "/pfad/außerhalb/midgardcp"` (optional).

## 2. Arbeitsregeln (verbindlich, wie RustyGRF)

1. **Kein Remote, kein Push** ohne ausdrückliche Freigabe. Lokale Commits klein, Nachrichten kurz, mit
   `Co-authored-by`-Trailer.
2. **Keine Spieldaten und keine Geheimnisse** im Repo (GRFs, Sprites, Dumps, `.env`, Schlüssel). `.gitignore` schließt sie aus.
3. **Nie gegen die Live-Datenbanken entwickeln.** Nur lokale Docker-Realms (Referenz-Fork `tools/docker`) oder Dev-Compose.
4. **Messen statt vermuten** – Annahmen über rAthena-Verhalten mit Datum und Realm in [02](02-rathena-integration.md) eintragen.
5. **Tests zuerst** für die Abnahme des Meilensteins; nach jedem Meilenstein die Prüfkette aus [10](10-roadmap.md).
6. **Aktuelle APIs über context7/docs.rs** prüfen (axum, sqlx, utoipa, Tailwind v4, shadcn, TanStack), nicht aus dem Gedächtnis.
7. **Neue Abhängigkeit nur mit Lizenzprüfung** (cargo-deny, `THIRD-PARTY.md`).
8. **Fragen**, wenn eine Entscheidung den Plan ändert (Architektur, Lizenz, Sicherheit, Datenmodell); offene Fragen als
   GitHub-Issue (Label `question`) bzw. im Pull Request.
9. Zweite Meinung (Review durch ein anderes Modell/Agent) für: Zustellung/Outbox, Auth/Sessions/CSRF, Zahlungs-Webhooks.

## 3. Tests

| Ebene | Werkzeug | Inhalt |
|---|---|---|
| Unit | `cargo nextest` | Parser (YAML, Conf, Markdown), Hashing, Drop-Formel, Validierung |
| Integration | `testcontainers` (Postgres 17, MariaDB 11 mit rAthena-Schema) | jede Schreib-Operation aus 02 §4, Schema-Erkennung, Outbox-Abgleich mit Fault-Injection |
| Chaos | `crates/midgard-delivery/tests/chaos.rs` (`MIDGARD_CHAOS_RUNS`, `MIDGARD_CHAOS_SEED`) | Zustellung unter zufälligen Abbrüchen, Pausen und Parallelität; Abnahme 1 000 Läufe |
| Snapshot | `insta` | `realm probe`, OpenAPI-Dokument, Mail-Vorlagen |
| Frontend | Vitest + Testing Library | Komponenten, Theme-Tokens, Formulare, Übersetzungen vollständig (`locales.test.ts`) |
| Anmelden mit Anbietern (Hand) | `scripts/dev-oauth.sh` | Dev-Server mit allen vier Buttons gegen einen lokalen Ersatz für Discord, Google, Apple (`form_post`, Wegwerf-Schlüssel) und Steam; nur Entwicklung |
| E2E | Playwright | Kernabläufe gegen Binary + Dev-Compose; IDOR-Matrix über alle Routen |
| Echt-Messung | Referenz-Fork lokal + Client (Windows-VM) | RODEX, Cash-Points, Offline-Checks, Login mit angelegtem Konto |
| Sicherheit | `cargo deny`, `cargo audit`, `pnpm audit`, `cargo fuzz` | Lieferkette, Parser |

## 4. Lizenzen

- Projekt: `MIT OR Apache-2.0`.
- **Keinen Code übernehmen** aus FluxCP (LGPL-3.0), go-racp (GPL-3.0) oder sinaro-cp (eigene Lizenz) – nur Ideen.
- zrenderer (MIT): Portierung des Resolvers erlaubt, mit Namensnennung in `NOTICE` und im Dateikopf.
- RustyGRF (MIT OR Apache-2.0): Abhängigkeit unproblematisch; Teile von RustyGRF sind von Tokeiburus ACT/GRF Editor
  abgeleitet (mit Erlaubnis), Hinweis in `NOTICE` übernehmen, sobald das Feature `rustygrf` gebaut wird.
- shadcn/ui (MIT), Radix (MIT), Tailwind (MIT), Lucide (ISC) – im Frontend-`THIRD-PARTY` führen.
- Gravity-Inhalte (Sprites, Icons, Texte) sind nie Teil von MidgardCP.
