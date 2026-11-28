# 10 – Roadmap

Jeder Meilenstein hat eine **Abnahme** (messbar). Nichts gilt als fertig, bevor sie bestanden ist. Nach jedem Meilenstein:
`cargo fmt --check`, `cargo clippy -D warnings`, `cargo nextest run`, `cargo deny check`, `pnpm lint`, `pnpm typecheck`,
`pnpm test`; Ergebnis mit Messwerten hier eintragen (wie bei RustyGRF).

Zuordnung zu den Phasen des Handovers: Phase 1 = M0–M2, Phase 2 = M3–M5, Phase 3 = M6–M7, Phase 4 = M8 (M9 = später).

## M0 – Planung und Grundlagen
- [x] Repo `~/Dev/MidgardCP` angelegt, `git init` (Branch `main`), **kein Remote, kein Push** (2026-11-25).
- [x] Lizenz `MIT OR Apache-2.0`, Dateien `LICENSE-MIT`, `LICENSE-APACHE`.
- [x] Recherche: FluxCP, andere Panels, zrenderer, rAthena-Fakten, Zahlungen/Vote ([12-landscape.md](12-landscape.md)).
- [x] Planung `docs/00`–`13`, Masterprompt und Rückfragen v1 (nicht im öffentlichen Repo).
- [x] Kompatibilitätslücke OdinGuard O1 (`og_flag` in `odinguard.sql`) behoben und in MariaDB 11 eingespielt; Aufgaben in
  RustyGRF- (`docs/integration-midgardcp.md`), OdinGuard- (`docs/INTEGRATION.md` §9a) und OpenThorPatcher-Doku
  (`docs/ROADMAP.md` M9) eingetragen.
- [x] Unabhängiges Plan-Review gegen den rAthena-Quelltext (2026-11-25): 12 Befunde, alle eingearbeitet (Zustellung nur
  RODEX mit Beleg/Rückruf, MyISAM-Erkennung, PACKETVER-Anhangsgrenze, `mail.type`, feldweises YAML-Overlay,
  Sitzungswiderruf, Re-Auth beim Verknüpfen, Zustell-Spike nach M1, eigener Renderer nach v1).
- [x] Rückfragen v1 beantwortet (2026-11-25); v2 (Punkte 21–24) offen, Empfehlungen gelten vorläufig.
- [x] Backend-Versionen geprüft (crates.io, Changelogs): axum 0.8, sqlx 0.9 (Breaking Changes notiert), tokio 1.54, clap 4,
  serde-saphyr 2.2 (YAML-Entscheidung), cargo-deny grün. Frontend-Versionen (Tailwind v4, shadcn, TanStack) prüfe ich zu M2.
- [x] Toolchain: Rust 1.100, pnpm 12.23 installiert, Docker 29.

## M1 – Gerüst und Realm-Zugriff (Phase 1)

**Stand 2026-11-25 (Apple Silicon, Dev-Compose: Postgres 17, MariaDB 11.8 mit dem SQL von Referenz-Fork HR/M-LR):**
- [x] Workspace `midgard-core`, `-store`, `-rathena`, `-yaml`, `-server`; Binary `midgardcp` mit `serve`, `migrate`,
  `setup-token`, `realm probe`, `yaml check`, `healthcheck`. Konfiguration TOML + `MIDGARD__…`-Env, Passwörter über
  `password_env`/`password_file`.
- [x] `serve`: Migrationen beim Start, Setup-Token einmalig im Log (nur Hash in der DB; Neustart zeigt kein neues),
  Realm-Proben im Hintergrund nach `realm_capability`, SIGTERM fährt sauber herunter. `audit_log` ist append-only (Trigger).
- [x] `/healthz` 200; `/readyz` 200 mit `{"postgres":"up","realms":[hr up, mlr up, down down]}` – ein toter Realm macht
  den Dienst nicht unready; ohne Postgres 503 (Unit-Test).
- [x] `realm probe`: HR = ok, RODEX/enchantgrade/Optionen/VIP/OdinGuard/Beleg/Claim erkannt, `claim` bereit; M-LR = ok,
  ohne OdinGuard, `rodex` bereit; **67 Tabellen MyISAM** (u. a. `login`, `char`, `inventory`, `storage`, `acc_reg_num`),
  `mail`/`midgardcp_*` InnoDB. Toter Realm: Exit 1 mit „database not reachable“. Integrationstest `probe_dev.rs`.
- [x] `yaml check` (Release): HR 29 366 Items, 2 682 Monster, 193 MVPs in **415 ms**; Import-Overrides erkannt (2 Item-,
  9 Mob-Updates). Gegenprobe mit einem unabhängigen Zähler: gleich (der Zähler übersah zuerst zwei `Id`-Zeilen mit
  Kommentar). Keine Drops mit unbekannten Items.
- [x] **Fund in M-LR:** `db/import/mob_db.yml` hatte die Einträge zwischen `Header` und `Body` (kein `Body:`) → ungültiges
  YAML, rAthena überspringt die Datei (BG-Wächter, Bomberman, Guild Skill Flag fehlten). Fix lokal in `Referenz-Fork (M-LR)`
  (inzwischen auf `origin/m-lr`, Commit `a0b1aa238`); danach 2 682 Monster wie HR.
- [x] 22 Tests (Unit + Integration), `cargo fmt`, `clippy -D warnings`, `cargo deny` grün (Ausnahme `webpki-roots`
  CDLA-Permissive-2.0; `chrono` durch `time` ersetzt wegen RUSTSEC-2026-0543).
- [x] **Zustell-Spike (2026-11-25):** `midgard-rathena::delivery` (Beleg zuerst, RODEX und Claim, Tombstone, Verfolgung,
  Rückruf nur bei Offline-Empfänger), Migration `0002_escrow`, Crate `midgard-delivery` (start/write/complete, reconcile,
  track, recall). 8 Integrationstests gegen rAthenas echtes `main.sql`, je Test eigene Postgres- und MariaDB-DB:
  Normalfall + Abholen; **16 parallele Ansprüche → genau 1 Mail**; Absturz nach dem Spiel-Commit → Abgleich findet ihn;
  **pausierter Arbeiter nach Tombstone → schreibt nichts, auch nicht nach Wechsel auf den Kurier**; Rückruf wartet bei
  Online-Char und nimmt nie Abgeholtes; Verfolgung ruft 14,5 Tage alte Mail zurück; Ablehnungen (fremder Char, volles
  Postfach, 2 Anhänge auf PACKETVER 20140115) schreiben nichts. Alle Operationen laufen mit dem engen `midgard_rw`.
- [x] **Code-Review des Spikes (2026-11-25):** kein Pfad zur Doppelzustellung gefunden (Beleg-Insert und Tombstone
  werden von InnoDB über den Primärschlüssel serialisiert; jedes `release`/`settle` ist an die `delivery_id` gebunden).
  Vier Verlust-/Fehlzuordnungs-Fehler behoben, je mit Test: (1) Verfolgung konnte an 500 ewig wartenden Zeilen hängen
  bleiben → Rotation über `checked_at`, nur konfigurierte Realms, Fehler pro Zeile isoliert (auch im Abgleich);
  (2) eine von rAthena gelöschte Mail (Ablauf, Char gelöscht) galt als „abgeholt“ → nur vor dem Ablauf (Spieler können
  Mails mit Anhängen nicht löschen, `clif_parse_Mail_delete`), sonst `needs_review`; (3) Mengen über `MAX_AMOUNT`
  (30 000, `amount` ist 16 Bit) wären still verloren → abgelehnt; (4) Absturz nach `mark_received` führte zu
  `needs_review` → `received`. Testlücke: ohne Datenbanken liefen die Integrationstests „grün“ → `MIDGARD_REQUIRE_DB=1`
  lässt sie dann fehlschlagen (Gegenprobe: 13/13 rot). Stand: **37 Tests grün**.
- [x] Offen aus dem Review (M6): `nameid` und Stapelbarkeit gegen die Item-DB des Realms prüfen, bevor geschrieben wird
  (unbekannte Items überspringt der Map-Server beim Abholen) – erledigt mit der Inbox (`item_unknown_in_realm`,
  `item_not_stackable`).
- [x] Kurier-NPC (`claim`) gegen lokalen Map-Server (M6, `scripts/check-companion-npc.sh`).
- [x] ~~RODEX-Sichtbarkeit und Kurier-NPC im echten Client (Windows-VM)~~ – entfällt (Inhaber 2026-11-27: Referenzserver nutzt
  kein RODEX; Kurier-NPC gegen den echten Map-Server geprüft).
- [x] **Git-Sync der Realm-Daten (2026-11-25):** `data.source = "git"`, `midgardcp realm sync <id>`, Sync beim Start und
  periodisch; Tests mit lokalem Repo (nur `db/`, `conf/`, `src/config/`; lokale Änderungen werden überschrieben;
  Token erscheint nicht in Fehlern). Echt geprüft gegen ein privates Fork-Repo.
- [x] **Realm-Conf lesen:** `feature.rodex`, `mail_return_days` (rAthena-`import:`-Regeln); `realm probe` und `yaml check`
  zeigen sie, `delivery = "rodex"` bei abgeschaltetem RODEX ist ein Fehler (Exit 1).
- [x] **Referenz-Fork `feature.rodex` (Rückfrage 21):** Schalter in `src/custom/battle_config_*.inc`, geprüft in
  `mail_invalid_operation` (alle Mail-Pakete), `mail_openmail`, Login-Hinweis; Nachricht 1549. Map-Server in Alpine
  gebaut, Option wird gelesen. Referenzserver HR (`development`) und M-LR (`m-lr`) auf `off` – lokal, nicht gepusht.
- [x] **OdinGuard O6 (Rückfrage 23):** Befehls-Queue `og_command` im Map-Server (siehe [07](07-ecosystem.md));
  MidgardCP erkennt sie (`odinguard_commands`), Operation `KickOnline` im Datenvertrag, Recht in `grants.sql`.
  Laufzeittest im gebauten Map-Server gegen die Dev-MariaDB (Ablauf nach Frist, keine SQL-Fehler); Kick eines
  eingeloggten Spielers steht noch aus (Client). Upstream-rAthena + Patch baut.

- Workspace-Crates laut [01](01-architecture.md), `midgardcp serve|migrate|realm probe|yaml check|setup-token`.
- Konfiguration (Datei + Env), Logging, `/healthz`, `/readyz`, Postgres-Pool + erste Migration, MariaDB-Pools je Realm.
- Schema-Erkennung (`RealmCapabilities`), Grants-Prüfung.
- YAML-Loader: Items (inkl. Imports und `db/import`-Overlay), Mobs, Castles; Statistik.
- Dev-Compose mit rAthena-Schema + Seed.
- **Abnahme:**
  - `realm probe` gegen Referenz-Fork HR **und** M-LR (lokal in Docker): Fähigkeiten korrekt (RODEX ja, enchantgrade ja,
    VIP laut Build), JSON-Ausgabe als Snapshot-Test.
  - `yaml check` lädt HR und M-LR: Anzahl Items/Mobs = Anzahl `Id`-Einträge (Gegenprobe mit einem Python-Zähler), Import-
    Overrides angewendet (Testfall: ein Custom-Item aus `db/import/item_db.yml`), Ladezeit < 1 s **[Ziel]**.
  - `/readyz` meldet einen abgeschalteten Realm als `down`, Dienst bleibt `ready`.
  - Messung RODEX: Mail per SQL eingefügt bei **eingeloggtem** Char → nach Postfach-Neuladen sichtbar, Anhang abholbar,
    zweites Abholen unmöglich; Ergebnis mit Client-Datum in [02](02-rathena-integration.md) eintragen.
  - **Zustell-Spike (Review 2026-11-25):** minimale Kette PG-Anspruch → InnoDB-Beleg + Mail → PG `in_game` → Abgleich →
    Rückruf, gegen Referenz-Fork lokal. Tests: 2 gleichzeitige Ansprüche (genau einer gewinnt), pausierter Arbeiter läuft nach
    dem Abgleich weiter (keine zweite Mail), Absturz nach jedem Schritt, abgeholte + gelöschte Mail, Rückruf während des
    Abholens, Engine-Prüfung (MyISAM-Tabellen werden erkannt), PACKETVER < 20150513 → 1 Anhang.
  - Zustellweg `claim`: Kurier-NPC gegen lokalen Referenz-Fork-Map-Server (ROW_COUNT über dieselbe Verbindung, doppelter
    Klick/zwei Chars gleichzeitig → eine Ausgabe, volles Inventar → Zeile bleibt `open`).
  - Messung Sichtbarkeit: per SQL eingefügte Mail bei eingeloggtem Char – nach Öffnen? nach Aktualisieren? nach Relog?

## M2 – Konten und Sicherheit (Phase 1)

**Stand 2026-11-26:**
- [x] Setup-Token, Master-Konto (Registrierung ohne Konto-Erkennung, Bestätigung per Mail, Login, Reset), Sessions mit
  Rotation, CSRF + Origin, Rate-Limits (nur Fehlversuche, je Ziel und Client-Netz), TOTP mit Recovery-Codes, Re-Auth,
  Audit-Log, Spielkonten anlegen/verknüpfen (MD5/Plain), globaler Realm-Switcher. Regeln in [04](04-security.md) §2.
- [x] Frontend (React 19, Vite, Tailwind 4, shadcn/ui, TanStack Router/Query, i18n de/en, Theme-Tokens), in die Binary
  eingebettet (vorkomprimiert br/gzip, `immutable` für Assets, ETag), CSP ohne Inline-Script.
- [x] OpenAPI 3.1 aus denselben Routen (`utoipa-axum`), `midgardcp openapi`, `docs/openapi.json` per Test aktuell
  gehalten, Redocly-Lint gültig; TS-Typen daraus (`pnpm gen:api`, `pnpm check:api`).
- [x] Code-Review der Anmeldung: 8 Funde behoben (u. a. Sperre fremder Konten durch Fehlversuche, Session-Fixation beim
  zweiten Faktor, Konto-Erkennung bei der Registrierung, Speicherwachstum der Limiter, Recovery-Codes mit zu wenig
  Entropie, Abmelde-Cookie ohne `__Host-`-Attribute, Verknüpfen ohne bestätigte Adresse, Start ohne SMTP).
- [x] **E2E (`scripts/e2e.sh`, Playwright + echter Login-Server):** Setup → Admin aktiviert 2FA → Ab- und Anmelden mit
  TOTP → Spieler registriert sich, bestätigt über den Link aus Mailpit, meldet sich an → Spielkonto im HR → rAthena-
  Login-Server (Referenz-Fork HR, `use_MD5_passwords: yes`) antwortet auf `0x0064`: falsches Passwort `Invalid password`,
  richtiges `Authentication accepted` (dann „no char-server online“, da nur der Login-Server läuft). 29 s.
- [x] Sicherheitstests: CSRF ohne/mit falschem Token und fremdem `Origin` = 403; Rate-Limit greift, der Besitzer meldet
  sich trotzdem von anderswo an; `/setup` nach Abschluss = 404; Passwort-Reset beendet auch ein gestohlenes Cookie;
  Bob sieht Annas Spielkonten nicht. Bisher trägt keine Route fremde Objekt-IDs (alles hängt an der Session) – der
  automatische IDOR-Test über alle Routen wird mit den ersten ID-Routen in M3 (Charaktere) Pflicht.
- [x] Argon2id (19 MiB, t = 2): Prüfung 12 ms, Hash 14,5 ms (Release, Apple M5 Pro); auch auf einem 5× langsameren
  VPS-Kern weit unter 300 ms.
- [x] Hinter Easypanel: `security.trusted_proxies` nimmt Netze (`10.0.0.0/8`), IPv4-in-IPv6 wird normalisiert,
  ungültige Einträge stoppen den Start.
- [x] 63 Rust-Tests, 4 Vitest, 1 E2E; `clippy -D warnings`, `cargo deny`, `tsc`, `oxlint` grün.
- [x] RBAC (Rollen/Rechte statt `is_admin`) mit den ersten Admin-Seiten (Migration 0006, Staff → Rollen).
- [x] **Deployment vorgezogen (aus M8):** `docker/Dockerfile`, `docker/docker-compose.yml`, Easypanel-Compose mit
  `.env.example`; lokal mit externem Realm-Netz und Git-Realm-Daten geprüft ([09](09-deployment.md) §0). Dabei behoben:
  deaktivierte Realms wurden synchronisiert; eine beim Start nicht erreichbare Realm-DB wurde nie erneut geprüft
  (jetzt 1 min bei Fehler, sonst alle 15 min); leere `*_GIT_TOKEN`/`SMTP_PASSWORD` galten als Zugangsdaten.
  Build-Speicher gemessen (2 Jobs: 1,42 GB). Multi-Arch-Images in GHCR und CI: M8 (siehe unten).

- First-Boot-Setup-Token, Master-Konto (Registrierung, Bestätigung, Login, Reset), Sessions, CSRF, Rate-Limits,
  TOTP, RBAC, Audit-Log, Spielkonten anlegen/verknüpfen (MD5/Plain), Realm-Switcher.
- Frontend-Gerüst: Router, Layout, Theme-Tokens, Default-Theme (erste Fassung), i18n de/en, Login/Register/Setup/`/me`.
- OpenAPI ab dem ersten Endpunkt (`utoipa`) und generierter TS-Client; CI prüft, dass er aktuell ist.
- **Abnahme:**
  - E2E (Playwright): Setup → Admin mit 2FA → Spieler registriert → Spielkonto im HR anlegen → Ingame-Login mit dem Konto
    gelingt (echter Login-Server, MD5).
  - Sicherheitstests: CSRF ohne Token = 403; fremde `account_id` in jedem Endpunkt = 404/403 (automatischer IDOR-Test über
    alle Routen mit zwei Konten); Rate-Limit greift; `/setup` nach Abschluss = 404.
  - Argon2-Parameter gemessen (Login < 300 ms auf dem Server).

## M3 – Spieler-Hub (Phase 2)

**Stand 2026-11-26 (Teil 1: öffentliche Seiten):**
- [x] Serverstatus: TCP-Prüfung von Login/Char/Map je Realm alle 30 s, Spieler und Autotrade-Händler getrennt (GMs
  weder gelistet noch gezählt), bei geschlossenem Map-Port 0 (stehengebliebene `online`-Flags), Spitze 24 h, Rekord
  (bleibt beim Aufräumen), „online seit“, Verlauf in Postgres (Probe bei Zustandswechsel und alle 5 min, 90 Tage).
  Die Seite fragt alle 15 s nach (Antwort aus dem Speicher) – ohne Neuladen < 60 s, ohne WebSocket.
- [x] Wer ist online (Spieler/Händler), Rankings Base/Job/Zeny/PvP/MVP mit Klassenfilter (Reit-/Trans-Varianten
  eingeschlossen, 196 Klassen aus rAthenas `enum e_job`), Gilden-Ranking mit Burgen, Burgbesitz mit Namen aus
  `castle_db.yml`. Top N einstellbar (`[public]`), seitenweise.
- [x] Cache: eine Abfrage je Schlüssel gleichzeitig, bei DB-Fehler der letzte Stand. Gemessen ungecacht: Top 100 aus
  10 000 Chars **3,9 ms**, Online-Zähler 2,6 ms (MariaDB 11.8, Dev) – Abnahme „< 50 ms aus dem Cache“ erfüllt.
- [x] PvP-Companion-Script `companion/npc/midgardcp_pvp.txt`: vom Map-Server aus Referenz-Fork HR `11aed9ba9` fehlerfrei
  geladen; Gegenprobe mit absichtlichem Syntaxfehler meldet die Zeile (`scripts/check-companion-npc.sh`).
  **Korrektur:** Der erste Lauf nutzte ein im Checkout liegendes Binary vom 14.11. (älter als der Quellcode) und
  meldete deshalb `bgskill`/`noecall`/Statuspunkte als Fehler, die es im aktuellen Stand nicht gibt. Seitdem bauen
  E2E und Script-Prüfung rAthena aus dem Commit (`scripts/rathena-image.sh`, Image-Tag = Commit).
  **Offen:** Laufzeittest mit zwei Clients (Kill zählt, gleiche IP nicht, 5-min-Sperre je Paar).
- [x] Funde: rAthena-Variablennamen ohne Groß/Klein (Abfrage angepasst, Test war falsch herum); Referenzserver hat
  `log_mvpdrop: no` → MVP-Ranking zeigt „nicht verfügbar“ statt leer; `castle_db`-Namen aus dem Realm-Checkout.
- [x] **Charaktere (Teil 2a):** Liste aller Chars der verknüpften Spielkonten je Realm, Detail mit Stats und
  Ausrüstung (Positionen aus `EQP_*`, Karten, Zufallsoptionen, Namen aus der YAML-Itemdatenbank des Realms).
  Selbsthilfe: zum Speicherpunkt, Farben/Outfit zurücksetzen, Slots tauschen – nur offline, eine Anweisung mit
  `online = 0` (Char-Server lädt Offline-Chars frisch aus SQL, `char_set_char_offline` löscht den Cache, char.cpp),
  Slot-Tausch beide oder keiner (JOIN auf abgeleitete Tabelle), nur mit den Rechten aus `grants.sql` getestet.
  Ohne Speicherpunkt (`save_map` leer) wird nicht verschoben (`no_save_point`).
- [x] **Automatischer IDOR-Test** (Abnahme aus M2): liest alle Routen mit `{char_id}` aus der OpenAPI-Beschreibung,
  ein zweites Konto bekommt überall 404 und ändert nichts. `operationId` ist jetzt eindeutig (Test).
- [x] **Anmeldung per E-Mail-Code** ([04](04-security.md) §2): HTTP-Test (keine Mail für Unbekannte, neuer Code ersetzt
  alten, einmalig, 5 Versuche je Code, 2FA bleibt Pflicht); E2E: der Spieler meldet sich im Browser mit dem Code aus
  Mailpit an.
- [x] **RBAC und erste Staff-Seiten:** Rollen `admin` (`*`), `gm`, `support` mit Rechten (`admin.dashboard`,
  `accounts.view`, `accounts.lock`, `game.ban`, `roles.manage`) und Rang; Staff braucht 2FA; niemand handelt gegen
  gleich-/höherrangige Konten oder sich selbst; rAthena-GM-Spielkonten (`group_id ≥ gm_group_min`) nur durch `*`;
  Grund Pflicht, alles im Audit-Log; der letzte Administrator behält die Rolle. Dashboard (Realm-Status, Zahlen,
  letzte Staff-Aktionen), Kontensuche (E-Mail, Name, Spielkonto), Konto-Detail mit Spielkonten aller Realms,
  Web-Konto sperren (beendet alle Sitzungen), Spielkonto bannen (Tage oder dauerhaft: `state = 5` bzw.
  `unban_time`, wie `login.cpp` prüft) und entsperren, optional Kick über OdinGuards `og_command`.
  Test: jede `/admin`-Route aus der OpenAPI-Beschreibung → 403 für Spieler und für Staff ohne 2FA.
- [x] **News (Teil 2c, Anfang):** Markdown, beim Speichern gerendert; rohes HTML erscheint als Text, Links/Bilder nur
  http(s)/mailto/relativ, Links mit `rel="noopener noreferrer nofollow"` (statt ammonia: dessen `cssparser` ist
  MPL-2.0, steht nicht auf unserer Lizenzliste – und ohne HTML-Durchreichung braucht es keinen Sanitizer).
  Entwurf/Veröffentlicht (erstes Datum bleibt), Anheften, Realm-Bezug; Recht `news.manage` (Admin, GM); Startseite
  (3 neueste), `/news`, `/news/<id>`, Editor mit Vorschau, Löschen in zwei Schritten, alles im Audit-Log.
  HTTP-Test: Support darf nicht, Entwürfe unsichtbar, fremder Realm unsichtbar, angeheftet zuerst, kein `<script>`.
- [x] **IP-Banns:** schreibt rAthenas `ipbanlist` (Recht `ip.ban`, Admin + GM). Nur die vier Formen, die
  `ipban_check` (ipban.cpp) prüft: `a.*.*.*`, `a.b.*.*`, `a.b.c.*`, `a.b.c.d`; `/8`/`/16`/`/24`/`/32` werden
  umgerechnet, `*.*.*.*` abgelehnt. Niemand bannt einen Bereich mit der eigenen Adresse. Dauerhaft = `rtime` 9999.
  Grund Pflicht (steht auch in `reason`), Audit-Log. HTTP-Test führt rAthenas eigene Abfrage aus (getroffen /
  nicht getroffen / nach Aufheben frei). Staff-Seite mit Live-Vorschau („203.0.113.* – 256 Adressen“), Sprung
  „Diese IP bannen …“ aus dem Konto-Detail.
- [x] **Rollen-Editor:** eigene Rollen neben `admin`/`gm`/`support` (Recht `roles.manage`). `admin` und `*` fest,
  eingebaute Rollen änderbar aber nicht löschbar, vergebene Rollen nicht löschbar; ohne `*` nur Ränge unter dem
  eigenen und nur eigene Rechte – niemand baut sich eine Rolle, die mehr darf als er. Rechte wirken ab der nächsten
  Anfrage (HTTP-Test: Support-Konto schreibt News, Recht entzogen → 403). Grund Pflicht, Audit mit Vorher/Nachher.
- [x] **Seiten und Downloads** (Recht `pages.manage`, Admin + GM): Seiten unter `/p/<adresse>` mit demselben
  sicheren Markdown wie News, Fußzeilen-Links, Entwürfe; Downloads strukturiert (Version, Größe, SHA-256 zum
  Kopieren, Link nur `https://`, `http://` oder `/…`, kein `//host`), damit die Launcher-API (M8) dieselbe Liste
  ausliefern kann. Editor-Bausteine geteilt (`MarkdownField`). HTTP-Test inkl. URL-/Prüfsummen-Prüfung.
- [x] **Startseite als Website (wie FluxCP):** Servername (auch Kopfzeile und Browser-Tab), Untertitel, Banner,
  Links (Discord wird Button), bis zu 6 Highlights, „Über den Server“ (Markdown) – Recht `site.manage`, nur Admins.
  Raten je Realm **automatisch aus der rAthena-Konfiguration** (`battle_athena.conf` samt Imports; gemessen: HR
  1 000x/500x, Drop 25x, Karten 1 000x; M-LR 75x/75x/10x/25x), Spielmodus aus den Realm-Daten.
  Banner-Upload: dekodiert und neu als JPEG (≤ 2400 px, Metadaten weg), höchstens 8 MiB, nur PNG/JPEG/WebP/GIF
  (SVG abgelehnt), Dateiname mit Zeitstempel → ein Jahr cachebar, alter Banner wird gelöscht. Body-Limit sonst
  weiter 64 KiB (eigene Middleware statt globalem Limit). HTTP-Test: Raten = Konfiguration, Links, Upload, 413.
- [x] **Gilden-Embleme:** direkt aus `guild.emblem_data` (Hex von zlib(BMP/GIF), wie `int_guild.cpp` schreibt),
  entpackt mit Obergrenze (256 KiB, Zip-Bomben abgelehnt), Magenta transparent, WebP unter
  `/media/emblem/<realm>/<gilde>.webp?v=<emblem_id>` (5 min Cache im Server, mit aktuellem `v` ein Jahr im Browser).
  In Gilden-Ranking und Burgbesitz; Dev-Seed mit vier erzeugten Emblemen.
- [x] **Öffentliche Charakter-Profile (opt-in):** Schalter „Öffentliches Profil“ und „Ausrüstung zeigen“ je Charakter
  (Standard privat). `/c/<realm>/<name>` zeigt Klasse, Level, Gilde mit Emblem, online, auf Wunsch Ausrüstung mit
  Icons. „Privat“ und „gibt es nicht“ antworten gleich (Namen werden nicht verraten). Sichtbar nur, solange das
  Spielkonto noch mit dem Web-Konto verknüpft ist, das das Profil freigegeben hat (bei jeder Anfrage geprüft).
  Rankings verlinken öffentliche Profile. Die neue `{char_id}`-Route läuft automatisch durch den IDOR-Test.
- [x] Fund: Veröffentlichungszeit von News kam von der Uhr des App-Servers, die Liste vergleicht mit `now()` der
  Datenbank – bei leicht abweichender Uhr (Docker-VM) war ein gerade veröffentlichter Artikel kurz unsichtbar
  (Test schlug sporadisch fehl). Jetzt setzt Postgres die Zeit.

- Charaktere (Liste/Detail/Ausrüstung), Selbsthilfe (Position, Look, Slot), Rankings (Jobs, Cache), Server-Status
  (TCP + Online-Zahl + Peak, WebSocket), News/Seiten/Downloads, Admin-Dashboard, Kontensuche, Banns, IP-Banns.
- Wer ist online (Autotrade-Filter), PvP-Ranking mit Companion-Script, Gilden-Ranking mit Burgen, Top N einstellbar,
  Anmeldung per E-Mail-Code (ohne 2FA zu umgehen), RBAC.
- **Abnahme:** Rankings für 10 000 Test-Chars < 50 ms aus dem Cache; Statusänderung (Map-Server stoppen) erscheint im
  Browser < 60 s ohne Neuladen; Selbsthilfe verweigert bei Online-Char (getestet mit eingeloggtem Client).

## M4 – Datenbanken (Phase 2)

**Stand 2026-11-26:**
- [x] Drop-Raten-Engine wie rAthena (linear, logarithmisch, `mob_item_ratio`, Caps, `Index`-Overrides), geprüft gegen
  den echten Map-Server: 737 Monster / 4 874 Drops, 0 Abweichungen (statt 20 Stichproben; [02](02-rathena-integration.md) §8).
- [x] Pre-Renewal-Erkennung über `src/custom/defines_pre.hpp` (Referenz-Fork HR/M-LR sind Pre-Renewal).
- [x] Monster-EXP nach `base/job/mvp_exp_rate`, gegen den Map-Server geprüft (`getmonsterinfo`, 1 018 Monster, 0
  Abweichungen bei 1000x/500x/300x).
- [x] Item- und Monster-Seiten mit Suche, Filtern, Wer-droppt-was und Client-Beschreibungen (`assets import` schreibt
  `item-text.json`; `--encoding` für nicht-koreanische Clients). Suche über alle Items gemessen (Referenz-Fork (HR), 6 179
  Items/1 036 Monster): langsamste Suche 2,5 ms (Debug) bzw. 0,4 ms (Release), Laden 1,0 s bzw. 0,11 s.
- [x] MCP-Server `midgardcp mcp` (stdio): 16 Lese-Tools auf den API-Handlern, Bann/Entbannen nur mit `--allow-write` +
  `confirm`, GMs ausgenommen, Audit; Status nur lesend (keine doppelten Messpunkte neben `serve`). Getestet gegen echte
  Datenbanken und per stdio mit dem Binary.
- [x] Händlersuche (`/market`, `cp_market`): Angebote und Gesuche aus `vendings`/`buyingstores`, Suche über die
  Item-Datenbank; geschmiedete Items ohne Karten (Test mit echtem Schema).
- [x] Item-Gruppen: Box-Inhalt und „Enthalten in“ auf der Item-Seite (und im MCP-Tool `cp_item`); Merge-Regeln wie
  rAthena, gegen Pre-Renewal und Renewal von Referenz-Fork geprüft ([02](02-rathena-integration.md) §8).
- [x] WoE-Verlauf: Besitzwechsel aus dem Status-Monitor (nur Änderungen, ein SQL-Befehl je Wechsel), „besetzt seit“,
  Verlauf auf `/castles` und per MCP; Test mit echtem Wechsel in der Datenbank.
- [x] Karten-Seiten: Spawns aus `npc/` wie der Map-Server (Orakel: 4 140 Spawn-Zeilen, 41 232 Monster, 1 225 Karten
  gleich), Minimaps aus dem Client, Spawns auf der Monster-Seite, MCP `cp_maps`/`cp_map`; `npc/` im Sparse-Checkout.
- [x] Log-Viewer (`/admin/logs`): zehn rAthena-Log-Tabellen, Rechte `logs.view`/`logs.chat` (Migration 0013),
  Chat-Abrufe im Audit-Log, Cursor-Seiten, Zeitlimit je Abfrage; Test gegen rAthenas `logs.sql`.
- [x] WoE-Zeiten aus Euphys Controller (`$WOE_CONTROL`, Burg-Reihenfolge gegen den Server geprüft), Realm-`timezone`,
  nächster Termin mit Countdown auf `/castles`. Für rAthenas `agit_controller.txt` gibt es keinen lesbaren Zeitplan.

**M4 abgeschlossen** (Stand 2026-11-26).

- Item-/Monster-/Karten-Seiten, Wer-droppt-was, Item-Gruppen, Drop-Raten je Realm (Formel), Händlersuche, WoE, Log-Viewer.
- MCP-Server `midgardcp mcp` (stdio, lesend; Schreiben nur mit `--allow-write` + Audit), Werkzeuge auf denselben
  Diensten wie die API.
- **Abnahme:** Drop-Rate von 20 Stichproben (normal, Boss, MVP, Karte) identisch mit Ingame-`@whodrops`/`@mobinfo` auf HR
  und M-LR; Suche über alle Items < 100 ms.

## M5 – Assets und Vorschau (Phase 2)

**Stand 2026-11-26 (vorgezogen):**
- [x] Item-Icons und Kollektionsbilder aus dem entpackten Client ([06](06-assets-and-rendering.md) §3), Auslieferung
  mit Cache/ETag, `<ItemIcon>` in der Ausrüstung (auch Karten). Abnahme „Anzahl Icons = Items mit Icon im Client“:
  13 570 von 13 570 vorhandenen Bilddateien zugeordnet, 0 unlesbar.
- [x] Monsterbilder: Sprites mit RustyGRF (`rgrf act render`) beim Extrahieren gerendert, Zuordnung über die
  Client-`datainfo`, auf Monster-, Karten- und Item-Seiten (964 von 1 036 Monstern; der Rest sind 3D-Modelle oder dem
  Client unbekannte Custom-Monster).
- [x] **ZIP-Upload im Admin-UI** (`/admin/assets`, `site.manage`): das Extract-Skript packt `<ziel>.zip` (nur was der
  Import liest, inkl. itemInfo); der Server speichert den Upload gestreamt (Grenze `server.asset_upload_mb`, Standard
  2 048, ohne 30-s-Timeout), entpackt nur erlaubte Pfade (UTF-8/CP949-Namen, kein `..`, max. 400 000 Einträge / 4 GiB),
  importiert im Hintergrund in einen Staging-Ordner und tauscht danach jede Art per Umbenennen aus (Manifest zuletzt,
  atomar). Abgebrochene Uploads melden `failed` und hinterlassen nichts; Reste eines Absturzes räumt `serve` beim Start
  weg. **Gemessen** mit dem Referenz-Client: ZIP 147 MiB (20 774 Einträge, 27 nicht gebraucht), Import 80 s
  (Debug-Build), Ergebnis identisch mit dem CLI-Import (13 570 Icons, 2 821 Monster-, 968 Kartenbilder).
- [x] **Einzelupload** für Custom-Items und -Monster (Icon, Item-Bild, Monsterbild) unter „Eigene Bilder“: eigener
  Ordner, geht dem Import vor und übersteht neue Imports; im Browser geprüft (Custom-Monster 20400 bekommt ein Bild,
  Löschen stellt den Ausgangszustand her).
- [x] **Client direkt lesen** (Variante C, RustyGRF als Bibliothek): `assets pack`/`assets import --client`, Server-
  Option `[assets] client_dir` mit Button und `auto_import` (prüft alle 10 min). Gemessen: byte-gleich mit dem
  Skript-Weg (13 570 / 13 570 / 968 / 2 821), Import 98 s, Pack 50 s (Debug); im Browser geprüft (automatischer Import
  nach dem Start, Status „aktuell“). Nebenbei behoben: kurze CP949-Ressourcennamen galten als UTF-8 (9 Icons fehlten).
- [x] Verschlüsselte GRFs: bewusst nicht unterstützt (Master-Client ist unverschlüsselt); klare Meldung statt stiller
  Lücken ([07](07-ecosystem.md) §1).
- [x] **Theme-Engine und -Editor** ([08](08-frontend-and-themes.md) §3): Presets `midgard`/`ember` + eigene unter
  `<data_dir>/themes`, `/theme.css` mit strenger Wertprüfung, Staff-Seite mit Farbwählern, Vorschau hell/dunkel,
  WCAG-Prüfung, Export/Import, Logo und Überschriften-Schrift. Im Browser geprüft (Referenzserver gespeichert → ganze Seite
  sofort umgestellt; Kontrastwarnung; Logo in Kopfzeile und Tab).
- [x] **Ember-Überschriften in Cinzel** (wie OpenThor-Patcher, SIL OFL, selbst gehostet).
- [x] **Paperdoll über zrenderer-Sidecar** ([06](06-assets-and-rendering.md) §5): Ressourcen-Export aus dem Client,
  Compose-Dienst, Bild in Charakterkarte und Profil, Cache. Abnahme gemessen: 92 ms erstes Bild, 4,6 ms aus dem Cache
  (Ziel „warm < 20 ms“ erfüllt); 20 Referenz-Looks gegen den eigenen Renderer erst mit M9.
- [x] **S3/R2** ([06](06-assets-and-rendering.md) §2): Spiegel der Bilder in einen S3-kompatiblen Bucket, Browser
  laden erst nach vollständiger Spiegelung von dort. Unit-Tests (Signatur gegen botocore, Schlüssel-Kodierung,
  Auswahl der Dateien, Umschalten), HTTP-Test mit Fake-S3 (Fehler, nur Änderungen, Löschen, Neustart, CSP) mit zwei
  Gegenproben; echt gegen SeaweedFS mit Signaturprüfung und im Browser geprüft.
- [ ] Atlas (erst messen: mit HTTP/2 und `immutable`-Cache vermutlich unnötig); Client-Auflösung nach RustyGRF R1
  umziehen.

- Asset-Store (lokal/S3), ZIP-Import, Einzelupload, WebP/Atlas; Feature `rustygrf` (Client-Import, Paket-Build);
  Paperdoll über zrenderer-Sidecar (optional); Theme-Editor. Eigener Renderer erst nach v1 (M9).
- **Abnahme:** Import aus dem Dev-Client: Anzahl Icons = Anzahl Items mit Icon im Client; Vorschau über den Sidecar für
  20 Referenz-Looks, gecacht (warm < 20 ms).

## M6 – Inbox und Community (Phase 3)

**Stand 2026-11-26:**
- [x] **Kurier-NPC** (`companion/npc/midgardcp_courier.txt`) für `delivery = "claim"`; `ROW_COUNT()` im echten
  Referenz-Fork-Map-Server gemessen (1, dann 0) per Test-NPC in `scripts/check-companion-npc.sh`.
- [x] **Inbox** `/me/inbox`: wartende Einträge mit Icon, Grund und Zustand; Ziel = verknüpftes Spielkonto (Kurier) bzw.
  Charakter (RODEX) im gewählten Realm; einzeln oder alle senden. Staff „Item schenken“ (`inbox.grant`). Item-Prüfung
  gegen die Realm-DB (offener Punkt aus dem Spike-Review). Abgleich + Verfolgung laufen jede Minute im Server.
  **Im Dev-Stack geprüft:** 3 Geschenke → eins gesendet → Claim-Zeile `open` + Beleg `sent` → Abholen per NPC-UPDATE →
  nach ≤ 1 min `received` in Inbox und Beleg. HTTP-Test mit echtem rAthena-Schema und Probe.
- [x] **Rücknahme durch Staff**: Inbox des Kontos auf der Staff-Kontoseite; „Zurücknehmen“ mit Grund. Wartend → sofort
  `revoked`; beim Kurier/im Postfach → erst `recall_one`, dann `revoked`; Abgeholtes bleibt abgeholt. HTTP-Test (Kurier-Zeile
  `void`, `already_received`, Rechte, Audit) und im Browser geprüft.
- [x] **Ledger** (Migration 0014): `ledger_entry` nur anhängbar, `wallet` als Cache unter Zeilensperre, Idempotenz-Schlüssel,
  stündlicher Abgleich; `/me/wallet`. Store-Test gegen Postgres: parallele Abbuchungen nie unter 0, gleicher Schlüssel einmal.
- [x] **Modul-Schalter**: `[features]` + Staff → Module; aus = kein Menüpunkt, Endpunkte 404 (im Browser geprüft).
- [x] **Tägliche Belohnung**: Kalender (Standard 7 Tage Tränke/Flügel/Box, editierbar, Item oder Punkte), Serie, Zeitzone,
  20 parallele Ansprüche → 1 gezahlt; Inbox-Eintrag „Tägliche Belohnung“. HTTP-Test und Browser.
- [x] **Vote-for-Points**: Formate von GTop100 und TopG an den Originalseiten geprüft (docs/12 §5), Adapter + generischer
  Postback, `/hooks/vote/{site}/{secret}`, Kürzel statt Name, Cooldown unter Kontosperre (20 parallele Callbacks → 1),
  Staff-Editor mit Vorlagen, Callback-URL zum Kopieren, Secret-Rotation, Log. **Abnahme-Punkt erfüllt:** falsches Secret →
  404, falsche Adresse/Key → 403 (HTTP-Test und gegen den Dev-Server mit curl).
- [x] **Tickets** (Migration 0016): Spieler `/me/tickets`, Staff-Warteschlange mit Notizen, Mail bei Antwort, Recht
  `tickets.manage` für Support/GM. HTTP-Test (fremdes Ticket → 404, Notiz unsichtbar, Limit 3, Mail, Audit) und im
  Browser mit einem reinen Support-Konto (Mail in Mailpit geprüft). Anhänge folgen.
- [x] **Discord-Webhooks**: Ereignisse Ticket, Registrierung, Staff-Aktion, Zustellproblem, Realm-Ausfall; HTTP-Test gegen
  einen lokalen Discord-Ersatz (versiegelt gespeichert, `@everyone` entschärft, Rollen-Ping, Testnachricht).
- [x] **DSGVO**: Export und Löschung (Spieler, Staff auf Anfrage) mit frischer Bestätigung; HTTP-Test prüft Vollständigkeit
  des Exports, keine Geheimnisse, Sperre bei laufender Zustellung, Pseudonymisierung, freigewordene Adresse und Spielkonto.
- [x] **Anmelden mit Discord, Google, Apple, Steam** (Migration 0017) und **Magic Link** (E-Mail-Link) für Anmeldung und
  Registrierung, Code als Rückfallweg in derselben Mail (Migration 0018). Buttons nach den Vorgaben der Anbieter,
  Sicherheit → Anmeldewege (verknüpfen/lösen), erstes Passwort, Bestätigung ohne Passwort (Code per Mail oder
  verknüpftes Konto). HTTP-Tests gegen einen lokalen Ersatz aller vier Anbieter (PKCE, `nonce`, Apple-ES256-Secret,
  Steam `check_authentication`, `state`/Cookie-Bindung, Gildenpflicht, keine Verknüpfung über gleiche E-Mail,
  `identity_taken`, `last_sign_in`, Re-Auth); im Browser mit Discord/Google/Steam-Ersatz und Mailpit geprüft. Beim
  Browsertest gefunden und behoben: Steam-Registrierung legte das Konto vor der Adressbestätigung an
  (Pre-Account-Hijacking) – jetzt erst nach Link/Code. Echte Anbieter brauchen eigene App-Registrierungen
  (Apple: bezahltes Entwicklerkonto).
- [x] **Chaos-Test (Abnahme M6)** `crates/midgard-delivery/tests/chaos.rs`: je Lauf ein Item gegen das echte rAthena-Schema
  mit gleichzeitigen Arbeitern (zufällig mitten im Ablauf getötet, auch während des Commits, oder pausiert), Abgleich
  mit erzwungen abgelaufener Lease, Tracking, Spieler (Login, RODEX abholen wie der Char-Server, Kurier-NPC), Rückruf und
  Rücknahme. Danach gilt: höchstens eine Kopie im Spiel, Inbox-Zustand stimmt mit dem Spiel überein, nichts hängt in
  `delivering`, keine Zeilen ohne Beleg, alle Pool-Plätze wieder frei. **Ergebnis 2 × 1 000 Läufe, 1 836 Abbrüche:
  0 Duplikate, 0 stille Verluste** (je ~50 s). Gefunden und behoben: (1) versteckte Transaktion nach Abbruch während
  `BEGIN` → Tombstone zurückgerollt → mögliches Duplikat (2/1 000); (2) Pool-Plätze gingen nach Abbrüchen dauerhaft
  verloren (Lauf 10× langsamer, am Ende 8/10). Details [02](02-rathena-integration.md) §5.3. Standard 250 Läufe,
  Abnahme mit `MIDGARD_CHAOS_RUNS=1000`.
- [x] **Sicherheitsreview (2026-11-26)** der neuen Anmeldewege, der Zustellung, RBAC, Uploads: 3 × MEDIUM, alle behoben
  mit Test, der ohne den Fix fehlschlägt – Steam-Registrierung an den Browser gebunden (Pre-Account-Hijacking),
  Open Redirect über Tab in `back`, Verknüpfen mit halb angemeldeter Session (2FA-Umgehung). Rest ohne Befund
  ([04](04-security.md) §2).
- [x] **Saisons** (Migration 0020, Modul `seasons`): Wertung Base-Level / MVP-Kills im Zeitraum / PvP-Kills im Zeitraum,
  Job startet, friert ein und zahlt aus (Item → Inbox, Punkte → Ledger), Gleichstand teilt den Platz, nicht verknüpfte
  Gewinner werden nachträglich bezahlt. HTTP-Tests (Validierung inkl. `mvp_log_off`, GMs ausgeschlossen, Endstand bleibt,
  jede Belohnung einmal auch über mehrere Läufe, Nachzahlung nach Verknüpfung, MVP-Fenster, PvP-Ausgangsstand) und
  Store-Test (2 gleichzeitige Abschlüsse → 1, 20 gleichzeitige Auszahlungen → 1 Buchung). Im Browser mit dem Dev-Realm
  geprüft: Live-Rangliste, „Jetzt beenden“, Auszahlung an ein danach verknüpftes Konto durch den Job.
- [x] **Ticket-Anhänge** (Migration 0021): Bilder bis 4 je Nachricht, Upload als Entwurf, Binden in der Transaktion der
  Nachricht, Neukodierung zu WebP (EXIF/GPS und Angehängtes fallen weg), Größen- und Pixelgrenzen vor dem Dekodieren,
  Abruf nur für Leser der Nachricht (Notiz-Bilder nur fürs Team), DSGVO-Export mit Bildern. HTTP-Test (Gegenprobe:
  ohne Rechteprüfung schlägt er fehl) und Unit-Tests der Neukodierung; im Browser geprüft (Datei, Einfügen aus der
  Zwischenablage, Staff-Ansicht). Dabei gefunden: die CSP blockierte die lokale Vorschau (`blob:`) → `img-src` ergänzt.
- [x] **Leistung und Speicher gemessen (2026-11-27)** ([09](09-deployment.md) §0): im Container mit zwei Realms 52 MiB
  im Leerlauf, 58 MiB Spitze unter Last (vorher 89/95); Lock-Konvoi im Cache behoben (Itemsuche ×7), Rohwerte der
  Item-/Monster-DB verworfen (−71 % je Realm), Spieldaten laden auf einem Thread. Je Fix ein Test, der ohne ihn
  fehlschlägt (Cache), bzw. Vorher/Nachher-Vergleich aller Detailantworten.
- [ ] Ausgabe an eingeloggten Char (Client).
- Escrow-Inbox mit RODEX (Beleg, Abgleich, Verfolgung, Rückruf vor Ablauf, Postfach-Kapazität), Ledger für Web-
  Währungen; Attendance; Vote (GTop100, TopG, Xtremetop100,
  Top100Arena – Specs vorher verifizieren); Tickets; Discord (OAuth, Webhooks); Saisons; DSGVO-Export/Löschung.
- **Abnahme:** Chaos-Test: Prozess an jeder Stelle des Zustellablaufs töten oder pausieren, parallele Ansprüche
  (Fault-Injection) → 1 000 Durchläufe, 0 Doppelzustellungen, 0 stillen Verluste (unklar = `needs_review`); Rückruf vor
  Ablauf gegen echten Server gemessen; Vote-Callback ohne Secret/IP = abgelehnt.

## M7 – Shop und Spenden (Phase 3, optional)

**Stand 2026-11-27:**
- [x] **Shop** (Migration 0022, Modul `shop`, Recht `shop.manage`): Produkte als Item-Stapel gegen Web-Währungen, Regel
  „nur Kostüme“ als Standard (beim Speichern und bei jedem Kauf), Limit pro Konto, Verkaufszeitraum, Kauf mit
  Bestätigung und Doppelklick-Schlüssel, Inbox-Zustellung, Erstattung durch Staff solange nichts zugestellt ist.
  Store-Test (parallele Käufe, Limit, Schlüssel, Erstattung nach Zustellung abgelehnt; Gegenprobe ohne Kontosperre
  rot) und HTTP-Test (Regel, Validierung, Kauf, Limit, Wechsel der Regel, Erstattung, Rechte, Audit; Gegenprobe ohne
  Regelprüfung beim Kauf rot); im Browser geprüft (Produkt anlegen mit Ablehnung eines Tranks, Kauf auf Deutsch und
  Englisch, Erstattung).
- [x] **Spenden über Stripe** (Migration 0023, Modul `donations`, Recht `donations.manage`): Pakete, Checkout-Session
  mit Idempotenz-Schlüssel, Webhook mit Signaturprüfung (gegen die Stripe-Doku geprüft), Gutschrift genau einmal nach
  API-Abruf der Session über drei Wege (Webhook, Rückkehrseite, Abgleich alle 10 min), anteilige Rückbuchung bei
  Erstattung, Chargeback hält alles zurück bis gewonnen, Fehlbetrag bei ausgegebenen Credits. **Abnahme-Punkt erfüllt
  (gegen Stripe-Ersatz):** jede Event-Art doppelt bzw. 10× parallel zugestellt → einmal gebucht, Rückerstattung bucht
  Gegeneintrag. Store-Test, HTTP-Test (je mit Gegenprobe), im Browser mit dem Dev-Ersatz (`scripts/dev-oauth.sh`:
  Bezahlseite, signierter Webhook, Rückkehr). Echte Sandbox: braucht ein Stripe-Konto des Inhabers.
- [x] **Spenden über PayPal** (Orders v2, gegen die OpenAPI-Schemas von PayPal geprüft): Order mit `PayPal-Request-Id`,
  Einzug nach Freigabe (Rückkehr, Webhook, Abgleich), Erstattung über `total_refunded_amount`, Disputes halten
  zurück bis gewonnen, Webhook-Prüfung per Postback mit Rohkörper. HTTP-Test gegen PayPal-Ersatz (10 parallele
  Zustellungen → 1 Einzug, 1 Buchung; falsche Summe; ausstehender Einzug; Abgleich; aufgegebene Order; Erstattung;
  Dispute; Token-Cache) mit zwei Gegenproben; im Browser mit dem Dev-Ersatz.
- [x] **Paketbilder und Umkleide:** fünf eigene Paketbilder (WebP mit Alpha), Bonus-Anzeige, „Beliebt“; PayPal-Knopf
  im PayPal-Stil. Umkleide im Shop: mehrere Kostüme zusammen am eigenen Charakter oder Novice, Slot-Regeln wie
  `pc_equipitem`, „Alle kaufen“. Unit-Tests (Slot-Regeln, Slots je Produkt; Frontend: Ersetzen, Summen), HTTP-Test
  (eigener Charakter, fremder → 404, Helm + Brille zusammen, leere/zu lange Liste, Regel; Gegenprobe „nur das erste
  Produkt“ rot); im Browser mit zrenderer geprüft.
- [x] **BTCPay und NOWPayments** (gegen BTCPays OpenAPI/Quelltext v2.4.7 und die NOWPayments-Doku geprüft): Rechnung
  je Zahlung, Gutschrift nur nach Abruf beim Anbieter, Abgleich (NOWPayments bis 8 Tage), Rückbuchung bei
  ungültig/erstattet. Unit-Tests (Signaturen, NOWPayments-Testvektor aus deren Node-Beispiel, Beträge in Cent je
  ISO-Währung) und HTTP-Tests gegen Ersatz-Server (10 parallele Webhooks → 1 Buchung; falsche Signatur; falscher
  Betrag; IPN behauptet „finished“, API sagt „waiting“; zweite Zahlung unter derselben Rechnung erstattet; Abgleich und
  Aufgeben) mit Gegenproben (ohne Betragsvergleich rot). Dabei gefunden: serde_json parst Floats standardmäßig nicht
  exakt gerundet (`float_roundtrip` an), und der Abgleich sah nur 2 Tage zurück (jetzt je Anbieter). Im Browser mit
  dem Dev-Ersatz (Bitcoin- und Krypto-Knopf, Bezahlseite, signierter Webhook/IPN, Rückkehr, Staff-Karten).
- [x] **Discord-Rollen für Spender** (Migration 0024, `[donations.discord]`, gegen discord-api-docs geprüft): Staff
  wählt Stufen aus den Rollen des Servers (nur solche unter der Bot-Rolle, mit „Rollen verwalten“), jeder Spender mit
  verknüpftem Discord bekommt die höchste erreichte; gezählt wie die Rückbuchung (Erstattungen und offene Chargebacks
  nicht). Abgleich nach Zahlung/Erstattung/Verknüpfen und alle 10 min, Discord wird nur bei Änderungen gefragt;
  „Jetzt abgleichen“. Spendenseite zeigt Stufen, Fortschritt und den Hinweis zum Verknüpfen. HTTP-Test gegen
  Discord-Ersatz (Rangfolge, Stufenwechsel, Erstattung, nicht auf dem Server, Chargeback, Lösen) mit zwei Gegenproben;
  im Browser (Staff wählt Stufen, Anmeldung mit Discord, Spende, Rolle im Ersatz-Server, Deutsch/Englisch). Nebenbei
  behoben: rein numerische IDs aus Umgebungsvariablen (`MIDGARD__OAUTH__DISCORD__CLIENT_ID=…`, Server-IDs) brachen den
  Start ab; ein neuer Test findet doppelte OpenAPI-Schemanamen (fand `Created` aus News und Shop – das Shop-Produkt
  stand mit Zahl statt UUID in der Beschreibung).
- **M7 abgeschlossen.**
- Shop, Credits, Stripe (Checkout + Webhooks), PayPal Orders v2 (+ Webhook-Signatur), BTCPay, NOWPayments; Rollen-Sync
  Discord; Abgleich-Jobs.
- **Abnahme:** Stripe-/PayPal-Sandbox: jede Event-Art doppelt zugestellt → einmal gebucht; Rückerstattung bucht Gegen-
  eintrag; Feature aus = keine Route/kein Menü (Test über Route-Liste).

## M8 – Ökosystem und Release (Phase 4)

**Stand 2026-11-27:**
- [x] **API-Keys und MCP über HTTP** (Migration 0025, Recht `api_keys.manage`): Keys `mcp_<Präfix>_<Secret>` nur als
  BLAKE2b gespeichert und einmal angezeigt, Erzeugen nur nach frischer Passwort-Bestätigung, Bereiche `mcp:read`/
  `mcp:write`, Rate-Stufen 120 bzw. 1200 Anfragen/min je Key, Ablauf, sofortiger Widerruf, Audit. `POST /mcp` nach
  MCP-Spezifikation 2025-06-18 (Streamable HTTP ohne Sitzungen/SSE, `Origin`-Prüfung, `MCP-Protocol-Version`), gleiche
  Werkzeuge wie `midgardcp mcp`; Schreib-Werkzeuge nur mit `mcp:write`, im Audit mit Key-Präfix. Unit-Test (Format),
  HTTP-Tests (Re-Auth, Validierung, Key nie wieder sichtbar, ohne/falscher/fremder Key, fremde Herkunft, unbekannte
  Protokollversion, Notification 202, Lese-Key ohne Schreib-Werkzeuge, Ban mit Schreib-Key + Audit, Widerruf, Ablauf,
  GET 405, Rate-Limit 121. Anfrage 429) mit zwei Gegenproben (nur Präfix geprüft; Schreiben ohne Bereich → rot). Im
  Browser erzeugt und widerrufen, mit dem offiziellen MCP Inspector (CLI) verbunden: 18 Werkzeuge, `cp_item` 909.
- [x] **Launcher-Seite** (Modul `launcher`): HTML ohne JavaScript für OpenThors `news_url` (Sandbox-Frame ohne same
  origin, im Patcher-Quelltext nachgelesen), Status/Spieler/WoE/News/Links, Theme-Farben, eigene CSP mit
  `frame-ancestors` für das Tauri-Fenster und `public.launcher_frame_ancestors`. Unit-Tests (Escaping, Auszüge,
  Policy, Status), HTTP-Test (Modul aus, Header, keine Cookies, XSS im Titel, Sprachen, Realm) mit zwei Gegenproben;
  in headless Chromium mit dem Sandbox-Frame des Patchers geprüft (sichtbar mit Origin `null`, fremde Seite blockiert);
  Karte unter Staff → Module mit Adresse und Vorschau.
- [x] **OdinGuard-Integration v1** (Modul `odinguard`): Staff → Anti-Cheat liest Flags, Ereignisse, Maschinen und
  verwandte Konten (gleiche Maschine oder ≥ 3 gleiche Hardware-Hashes) aus den `og_*`-Tabellen und schreibt nur, was
  OdinGuards `INTEGRATION.md` §9a erlaubt (`og_ban`, `og_flag.state`, `og_command` kick). GM-Maschinen nur für
  Administratoren, Audit für jede Aktion. HTTP-Test mit OdinGuards Referenz-SQL (Modul aus, Tabellen fehlen, Filter,
  Seiten, verwandte Konten, GM-Schutz, ungültige/unbekannte Maschine, Bann mit Kick, Fehlalarm und Aufheben je nur
  einmal, Audit) mit Gegenprobe (GM-Schutz aus → rot); doppelte `operationId` fällt jetzt auch beim Neuschreiben der
  OpenAPI-Datei auf. Im Browser als GM geprüft (DE/EN, GM-Maschine abgelehnt, Bann/Kick/Fehlalarm/Aufheben in der DB).
- [x] **FluxCP-Import** (Staff → Website, nur Administratoren): News und CMS-Seiten (eigener kleiner HTML→Markdown-
  Umsetzer statt html5ever, Ausgabe läuft durch den sicheren Renderer), Credits je Spielkonto vorgemerkt und beim
  Verknüpfen gutgeschrieben (Ledger-Schlüssel, nie doppelt); latin1-Tabellen mit UTF-8-Bytes werden richtig gelesen.
  Unit-Tests (Umsetzer: CKEditor-HTML, Listen, Zitate, Code, Tabellen, Entities, Escaping, Skripte/unsichere Links;
  Slugs; Zeichensätze), HTTP-Test (ohne FluxCP, GM → 403, Vorschau, Import, Umlaute aus latin1, Datum, Link, Seite mit
  Tabelle, belegter Slug bleibt, zweiter Lauf leer, späteres Verknüpfen bucht 500 Credits, Audit) mit Gegenprobe
  (Doppel-Import → rot). Im Browser mit FluxCP-Tabellen in der Dev-Datenbank übernommen.
- [x] **CI und Image** ([09](09-deployment.md) §1a): `ci.yml` (Frontend, `cargo deny`, fmt/clippy, alle Tests mit
  Datenbanken, E2E mit echtem Login-Server) gegen gepinntes upstream-rAthena und OdinGuard; `image.yml` baut amd64 und
  arm64 nativ, führt per Digest zusammen, SBOM + Provenance, cosign keyless; Dependabot. Dafür zwei Tests vom
  privaten Fork gelöst (Shop-Umkleide setzt `mode = "pre-renewal"`, WoE-Test lädt Euphys Controller über einen eigenen
  Datenbaum). Lokal: `actionlint`/shellcheck sauber, Suite grün gegen upstream in eigenem Compose-Projekt, upstream-
  rAthena baut als Login-Server-Image, Image baut nativ. Noch nicht auf GitHub gelaufen (nichts gepusht).
- [x] **Passkeys** ([04](04-security.md) §2): Hinzufügen/Entfernen unter Sicherheit, Anmelden ohne E-Mail und Passwort,
  Bestätigen sensibler Schritte; eigene WebAuthn-Prüfung auf `ring` (Lizenz), Einmal-Challenges in Postgres,
  Zählerprüfung im `UPDATE`. Unit-Tests mit Software-Authenticator (P-256, Ed25519; jede Prüfung einzeln abgelehnt;
  kaputtes CBOR ohne Panik), HTTP-Test (Bestätigung nötig, Optionen, Hinzufügen, Einmal-Challenge, Duplikat,
  Phishing-Origin, Anmelden, Replay, fremder User-Handle, unbekannter Schlüssel, Zähler, Bestätigen mit Passkey,
  Entfernen, Export, Kontolöschung) mit Gegenproben (Zählerprüfung aus → rot; Löschung ohne Passkeys → rot). Im
  Browser mit Chromiums virtuellem Authenticator: hinzufügen, nur mit Passkey anmelden, Entfernen mit Passkey bestätigt.
- [x] **Charakter drehen** ([06](06-assets-and-rendering.md) §5): Umkleide, Charaktere und Profil in allen 8 Richtungen
  des Spiels, Stehen/Gehen (APNG)/Sitzen; ziehen, Pfeiltasten, Knöpfe. Unit-Test (Aktionen je Richtung/Haltung,
  eigener Cache je Richtung), HTTP-Tests (Umkleide gedreht + gehend mit beiden Teilen, eigener Charakter sitzend,
  ungültige Richtung/Haltung 422, Profilbild in anderer Richtung neu gezeichnet) mit Gegenprobe (Richtung ignoriert →
  rot). Mit echtem zrenderer und Dev-Client geprüft: alle 8 Richtungen mit Helm + Brille, Ziehen/Tasten/Gehen im
  Browser.
- [x] **Widgets und CORS** ([07](07-ecosystem.md) §5a, Modul `widgets`): `/embed/status|news|rankings` zum Einbetten
  per `<iframe>` (ohne JavaScript/Cookies, Theme, hell/dunkel, DE/EN), CORS für die öffentliche Lese-API, beides
  optional auf `public.embed_origins` beschränkt; Code-Generator mit Vorschau unter Staff → Module. Unit-Tests (Origins,
  Pfade, Escaping), HTTP-Tests (Modul aus, Header, CORS nur öffentlich und ohne Credentials, Liste) mit Gegenprobe;
  von einer fremden Seite im Browser eingebettet und per `fetch` gelesen.
- [x] **Release-Vorbereitung 0.1.0:** Repo ohne Betreiber-Daten (Masterprompt und Rückfragen ausgelagert, Theme
  `ember`, neutrale Beispiele), englisches README, `CHANGELOG.md`, `SECURITY.md`, `CONTRIBUTING.md`, Version 0.1.0.
  **Sicherheitsreview** ohne offene hohe Befunde; behoben ([04](04-security.md)): API-Keys nie mächtiger als ihr
  Ersteller, Tageslimit für 2FA-Codes je Konto, keine Anmeldewege in unbestätigten Konten (Reset räumt auf),
  zrenderer gepinnt, ohne root und im eigenen Netz. Je Befund Test plus Gegenprobe.
- API-Keys/Scopes/Rate-Tiers, öffentliche API + OpenAPI, Launcher-Seite, OdinGuard-Integration v1, FluxCP-Import,
  CI (GitHub Actions: Tests, Lint, Audit, Multi-Arch-Image nach GHCR, SBOM, cosign), Easypanel-Doku, Passkeys,
  Widgets.
- **Abnahme:** Deploy auf dem Easypanel-Server neben Referenz-Fork HR/M-LR; OpenThorPatcher zeigt die Launcher-Seite; HWID-Bann
  aus dem Web wirkt beim nächsten Login; Sicherheitsreview ohne offene hohe Befunde. Danach erst Remote/Push (nach
  Freigabe des Inhabers).

## M9 – Später
- Eigener Paperdoll-Renderer (nach RustyGRF R1/R2, pixelgleich zu zrenderer bei 20 Referenz-Looks), direkte
  Lager-/Inventar-/Cash-Point-Gutschrift nur mit server-koordiniertem Protokoll,
  Launch-Tokens (Patcher + Login), Konto-HWID-Lock (OdinGuard O2), Crash-Upload (O3), MCP-Server über HTTP
  (`/mcp`, API-Key mit Scopes; lokal per stdio schon ab M4), Hercules-Unterstützung prüfen, Remote-Atcommands über
  Companion-Allowlist.
