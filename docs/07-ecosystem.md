# 07 – Ökosystem-Integrationen (RustyGRF, OdinGuard, OpenThorPatcher, Discord)

Alle Integrationen sind **optional**. Grundregel: Wo möglich ist die Schnittstelle ein **Datenvertrag** (Tabellen,
Dateiformate, signierte JSON), kein Laufzeit-Aufruf zwischen den Programmen. Das hält jedes Werkzeug allein lauffähig.

## 1. RustyGRF (Assets, Vorschau)

**Stand (gelesen 2026-11-25, `~/build/rustygrf-src`, Commit `63b76c2`):**
- Crates `rgrf-core` (Archive 0x102–0x300, Thor, RGZ, Lesen/Bauen) und `rgrf-formats` (SPR, ACT, PAL, BMP, TGA, GAT,
  GND, RSW, RSM, IMF, Lua 5.0/5.1 Compiler + Decompiler `luadec`, `lua_table`, `render`), Lizenz `MIT OR Apache-2.0`.
- `rgrf-formats::render::render_parts` zeichnet mehrere ACT/SPR-Teile mit Anker-Bindung (Headgear auf Body) – die Basis
  für Paperdolls. Abgeleitet von ACT Editor (Tokeiburu, mit Erlaubnis).
- `DATA.INI` lesen/bearbeiten ist seit Commit `97245f7` (2026-11-25) öffentlich: `rgrf_core::dataini::DataIni`
  (niedrigster Index gewinnt, Index 0 wird gelesen, CP949-Namen als Bytes). Die **Auflösung einer Datei** über alle
  Archive + lose Dateien („Archive schlagen lose Dateien“) steckt dagegen noch in `rgrf-cli/src/client_cmd.rs`.
- Schwere optionale Abhängigkeiten nur hinter Feature `lossy-audio`; GUI (Tauri) ist nicht im Workspace → als
  Bibliothek gut nutzbar.

**Nutzung in MidgardCP (umgesetzt 2026-11-26):** `midgard-assets` hängt immer (ohne Feature-Schalter) per Git an
`rgrf-core` und `rgrf-formats`, Revision `9b316b3` (`main`, öffentlich auf GitHub; `deny.toml` erlaubt genau dieses
Repo). Genutzt: `Archive`, `dataini::DataIni`, `GrfPath::key`, `act`/`spr`/`render`, `luac`/`luadec`. Weil R1 noch
fehlt, steckt die Client-Auflösung (DATA.INI-Reihenfolge, Archive vor losen Dateien) vorerst in
`midgard-assets::client::ClientFs`; sobald RustyGRF R1 hat, wird sie dorthin umgezogen. Revision aktualisieren:
beide Einträge in `crates/midgard-assets/Cargo.toml` gemeinsam ändern, dann `cargo deny check`. **Verschlüsselte GRFs
(GRF-Editor-Schlüssel) werden bewusst nicht unterstützt:** MidgardCP liest den unverschlüsselten Master-Client der
Admins; verschlüsselt wird erst beim Veröffentlichen, und der Schlüssel gehört nicht auf den Webserver. Ein
verschlüsseltes Inhaltsverzeichnis bricht mit einer klaren Meldung ab, verschlüsselte Einträge werden übersprungen,
gezählt und im CLI/auf der Staff-Seite gemeldet (von Hand geprüft mit `rgrf crypt`).

**Nötige Änderungen in RustyGRF** (in deren Roadmap eingetragen, Umsetzung vor MidgardCP-M5):
| # | Änderung | Warum |
|---|---|---|
| R1 | `rgrf-core::client::ClientFs`: Client-Ordner öffnen, `DataIni` (vorhanden) nutzen, Datei über alle Archive + lose Dateien nach Client-Regeln auflösen, `read(path)`, `exists(path)`, `list(prefix)` (öffentliche API, Logik aus `client_cmd.rs` herausgelöst) | MidgardCP, OpenThorPatcher und GUI brauchen dieselbe Auflösung |
| R2 | `rgrf-formats::character`: Resolver Job/Geschlecht/Haar/Headgear/Garment/Waffe → SPR/ACT/PAL-Pfade (Lua-Tabellen `jobidentity`, `accessoryid`, `accname`, `spriterobename`, `weapontable`) + Zeichenreihenfolge; Referenz: zrenderer `RESOLVER.md` (MIT) | Paperdoll in MidgardCP und Vorschau im GUI |
| R3 | `rgrf export-assets --client <dir> --out <zip>` (Icons, Kollektionen, Minimaps, Mob-Standbilder, `itemInfo` als JSON) im **Midgard-Asset-Paket-Format** (`manifest.json` v1, siehe 06 §3) | Betreiber ohne MidgardCP-CLI können Pakete erzeugen |
| R4 | `itemInfo*.lub` → strukturiertes JSON (`identifiedDisplayName`, `identifiedDescriptionName[]`, `slotCount`, `ClassNum`, `costume`) | Item-Texte |
| R5 | Stabile, dokumentierte Library-API (SemVer ab 0.x, `#[non_exhaustive]` an öffentlichen Enums) | Abhängigkeit über Git-Rev ohne Bruch |

## 2. OdinGuard (Anti-Cheat)

**Stand (gelesen, `~/Dev/ro-OdinGuard`, Commit `c7f9e22`):** Login- und Map-Server legen beim Start an
(`server/src/common/odinguard.cpp`, `og_sql_ddl`):
- `og_client (unique_id, account_id, first_seen, last_seen, last_ip, build, exe_code)` – Maschinen je Konto
- `og_component (unique_id, name, hash)` – Hardware-Hashes (Fuzzy-Matching k von n)
- `og_ban (id, unique_id, reason, banned_by, created, expires NULL=dauerhaft)`
- `og_event (id, time, unique_id, account_id, char_name, type, detail, action)`
- `og_flag (id, time, unique_id, account_id, char_name, rule, score, ban, detail, state open|banned|cleared)`

Keine HTTP-API, keine Webhooks; Crash-Dumps bleiben im Client-Ordner `odinguard-crash\`.

**Integration v1 (ohne Änderung an OdinGuard, M8) – umgesetzt:** Modul `odinguard` (aus per Vorgabe), Staff →
Anti-Cheat (`frontend/src/routes/admin/anticheat.tsx`), Tabellenzugriff in `crates/midgard-rathena/src/odinguard.rs`,
Endpunkte in `api/odinguard.rs`. Ob ein Realm OdinGuard hat, entscheidet die Tabelle `og_flag` (fehlt → 409
`odinguard_missing`).
- Lesen (`accounts.view`): Flags je Status (offen/gebannt/Fehlalarm/alle, 50 pro Seite, neueste zuerst), Ereignisse
  eines Kontos (100), Maschinen eines Kontos mit geltenden Banns und Konto-Sperre (`og_account_lock`, falls vorhanden),
  geltende Maschinen-Banns (200), „verwandte Konten“: gleiche `unique_id` (`machine`) oder mindestens drei gleiche
  Komponenten-Hashes mit einer anderen Maschine (`hardware`, z. B. nach Neuinstallation), jeweils mit GM-Kennzeichen.
- Schreiben (`game.ban`, `midgard_rw`): `INSERT og_ban` (Grund ≤ 255, `banned_by` = Staff-Name ≤ 24 Zeichen, Ablauf
  1–3650 Tage als `NOW() + INTERVAL` in der Uhr des Spielservers oder dauerhaft) plus optional `kick` über `og_command`
  mit der Maschinen-ID (der Map-Server trifft jeden Spieler auf dieser Maschine), `DELETE og_ban`,
  `UPDATE og_flag SET state='cleared'` (nur offene). Der Login-Server prüft `og_ban` bei jedem Login (`og_login.cpp`)
  **[gelesen]** → wirkt ohne Neustart.
- Schutz: nur Maschinen, die OdinGuard kennt (`og_client`, sonst 404); hat ein GM-Konto (`group_id ≥ gm_group_min`) die
  Maschine benutzt, darf nur ein Administrator bannen; Konten, deren Web-Konto gleich- oder höherrangig ist (oder das
  eigene), sind ebenso geschützt. Jede Schreibaktion steht im Audit (`odinguard.machine_banned`, `.ban_lifted`,
  `.flag_cleared`) und geht an den Discord-Staff-Kanal.
- Später: Discord-Benachrichtigung bei neuen Flags (Job pollt `og_flag`/`og_event` nach `id > last_seen_id`),
  Konto-Sperre als Selbstbedienung (O2), Crash-Upload (O3), MCP-Werkzeuge.

**Eigene HTTP-API in OdinGuard? [Entscheidung 2026-11-25: nein]**
- Eine API im Login-/Map-Server-Prozess wäre neue Angriffsfläche direkt im Spielserver (HTTP-Parser, Auth, TLS) und
  müsste mit jedem rAthena-Update gepflegt werden. Die Daten liegen ohnehin in der DB, die das Panel schon erreicht.
- Was HTTP wirklich braucht, gehört **in MidgardCP**: Crash-Upload vom Client (O3) und die Verwaltung des HWID-Locks (O2)
  sind MidgardCP-Endpunkte; OdinGuard liest bzw. schreibt nur Tabellen.
- Die eine echte Lücke des reinen DB-Vertrags ist **Echtzeit** (ein Web-Bann wirkt erst beim nächsten Login). Lösung ohne
  HTTP: eine Befehls-Queue in der DB (O6), die der Map-Server pollt.
- Betreiber ohne MidgardCP verlieren nichts: Ingame-Befehle und Studio bleiben.

**Nötige Änderungen in OdinGuard:**
| # | Änderung | Stand |
|---|---|---|
| O1 | `server/sql/odinguard.sql` (laut Kopf „Referenzkopie für manuelle Setups und das Web-Panel“) fehlte `og_flag` | **erledigt 2026-11-25** (Tabelle wie im DDL ergänzt) |
| O2 | Konto-HWID-Lock: Tabelle `og_account_lock (account_id, unique_id, created)`; Login-Server lehnt ab, wenn Lock-Einträge existieren und die Maschine nicht dabei ist. MidgardCP verwaltet die Einträge (Spieler aktiviert, bestätigt per Mail) | geplant (OdinGuard-Modul `hwid`) |
| O3 | Crash-Upload: Client lädt `odinguard-crash`-Dump nach Zustimmung an eine konfigurierte URL (`POST /api/v1/integrations/odinguard/crash`, Ed25519-signiert mit Build-Schlüssel oder Token aus dem Handshake) | geplant |
| O4 | Webhook-Ausgang (optional) statt Polling: Server schreibt Events zusätzlich in `og_outbox`, MidgardCP liest | nur falls Polling nicht reicht |
| O6 | Befehls-Queue `og_command (id, created, account_id, unique_id, command ENUM('kick','message'), arg, issued_by, state open/done/expired, done_at)`: jeder Map-Server prüft alle `og_command_interval_ms` (3 s) offene Zeilen, nimmt eine Zeile nur für eigene Online-Spieler per bedingtem `UPDATE` (höchstens einmal bei mehreren Map-Servern) und lässt nicht genommene nach `og_command_expire_s` (600 s) ablaufen. Bann = `og_ban` + `kick` | **erledigt 2026-11-25** (Referenz-Fork `da17a830f`/`m-lr` `0ec653764`, OdinGuard `0489b78`, Upstream-Patch neu erzeugt, baut auf rAthena `4cd08b7`; Laufzeittest: Tabelle, Ablauf, keine SQL-Fehler; Kick eines eingeloggten Spielers noch mit Client zu testen) |
| O5 | GRF-Manifest-Sync: Studio veröffentlicht das GRF-Manifest (Hashes) als Datei; MidgardCP zeigt Version/Unterschiede an, schreibt aber nichts | geplant, gemeinsam mit OpenThorPatcher M6 |

## 3. OpenThorPatcher (Launcher)

**Stand (gelesen, `~/Dev/ro-OpenThor-Patcher`, Commit `fc5d263` + lokale Änderungen):** Der Patcher lädt eine
**Ed25519-signierte** `patchlist.json` (Schema 1) mit `notice`, `news_url`, `news[{date,title,body}]`,
`changelog[{date,version,title,items}]`, `servers[{name,host,port}]` (TCP-Check alle 30 s), `website`, `links`.
`news_url` (https) öffnet eine Webseite **im** Patcher (eigener Tab).

**Integration v1 (ohne Änderung am Patcher, M8):**
- **Launcher-Seite** `/launcher?realm=<id>&lang=<de|en>` (**umgesetzt, M8**, Modul `launcher`): Status, Online-Zahl,
  nächste WoE, News, Vote- und Site-Links, ohne Login, `frame-ancestors` für das Patcher-Fenster, kein Tracking.
  Betreiber trägt sie als `news_url` ein. **Gelesen im Patcher (0.5.1):** `news_url` läuft in
  `<iframe sandbox="allow-scripts allow-popups">` ohne `allow-same-origin` – Cookies, Storage und API-Aufrufe der SPA
  gingen dort nicht; deshalb ist die Seite serverseitig gerendertes HTML ohne JavaScript (Selbst-Aktualisierung per
  `<meta refresh>`). Links öffnen mit `target="_blank"`; ob der Patcher solche Popups im Browser öffnet, entscheidet
  OpenThor.
- **JSON-API** `GET /api/v1/public/news`, `/changelog`, `/status` (öffentlich, gecacht) im Format, das der Patch Maker
  direkt übernehmen kann (`{date,title,body}` mit dem Markdown-Untermenge des Patchers: Absätze, `- `, `**`, Links).
- **Signaturschlüssel bleibt beim Patch Maker.** MidgardCP signiert keine Patchlisten (sonst wäre der CP ein Angriffspunkt
  für Client-Updates).

**Nötige/erwünschte Änderungen im Patcher:**
| # | Änderung | Priorität |
|---|---|---|
| P1 | Patch Maker: News aus dem Panel übernehmen | **umgesetzt (OpenThor 0.2.0):** Projektfeld `news_from` = `https://cp…/api/v1/news?realm=<id>&limit=10`; HTML wird in die Patcher-Markierung umgesetzt (Überschriften, Tabellen als `a \| b`, Listen, relative Links absolut); ist das Panel nicht erreichbar, bleiben die News des letzten Publish. Getestet gegen das Dev-Panel |
| P2 | Status im Patcher | **umgesetzt (OpenThor 0.2.0):** `status_url` = `https://cp…/api/v1/status`, `status_realm`; der Patcher zeigt „N online“ neben den Server-Punkten (alle 30 s). Kein neues Schema nötig |
| P3 | Launch-Token (passwortloser Start): Patcher holt nach Web-Login ein Einmal-Token; Login-Server akzeptiert es (Patch im OdinGuard-Login-Modul oder rAthena-Patch) | später (M9), braucht eigenes Sicherheitsdesign |

## 4. Discord

- OAuth2-Login und -Verknüpfung (siehe 04), optional Gildenpflicht (`guilds.members.read`), optional Rollen-Sync
  (Bot-Token, `Manage Roles`) für „verifizierter Spieler“, „Spender“ – M7.
- Webhooks je Ereignis (Registrierung, Ticket, Bann, OdinGuard-Flag, Realm down, Zustellfehler) mit Ratenbegrenzung und
  Wiederholung (429 `retry_after`).

## 5. Öffentliche API für Dritte

Siehe [11-api.md](11-api.md): versioniert, API-Keys mit Scopes (`public:read`, `status:read`, `rankings:read`,
`odinguard:write`, `patcher:read`), OpenAPI-Dokument unter `/api/v1/openapi.json`.

### 5a. Widgets für andere Websites (Modul `widgets`, umgesetzt, 0.1.0)

Für eine bestehende Server-Homepage, ein Forum oder eine Gilden-Seite: kleine Seiten zum Einbetten per `<iframe>`,
serverseitig gerendert, ohne JavaScript und Cookies, in Farben und Schrift des Themes.

| Adresse | Inhalt | Parameter |
|---|---|---|
| `/embed/status` | Login/Char/Map, Spieler online, Höchststand 24 h, laufende bzw. nächste WoE | `realm`, `lang`, `appearance` |
| `/embed/news` | Neueste News mit Auszug, Link auf den Artikel | dazu `limit` (1–10, Standard 5) |
| `/embed/rankings` | Rangliste | dazu `type` (`base`, `job`, `zeny`, `pvp`, `mvp`, `guild`) und `limit` (1–20, Standard 10) |

Gemeinsam: `realm=<id>` (Standard: erster Realm), `lang=de|en` (sonst Browser), `appearance=dark|light`. Beispiel:

```html
<iframe src="https://cp.example.org/embed/status?realm=main&appearance=light" width="320" height="220"
        style="border:0" title="Server status" loading="lazy"></iframe>
```

Staff → Module → Widgets erzeugt den Code mit Vorschau. Einbetten dürfen alle Seiten, außer `public.embed_origins`
nennt sie (`["https://example.org"]`). Dieselbe Liste öffnet die **öffentliche JSON-API** für Skripte dieser Seiten
(CORS, nur lesend, ohne Cookies; Pfade und Regeln in [04](04-security.md) §5): eine eigene Homepage kann
`fetch("https://cp.example.org/api/v1/status")` direkt aufrufen. Ohne Liste dürfen das alle Seiten.

## 6. MCP-Server für KI-Assistenten (umgesetzt, M4)

`midgardcp mcp` spricht MCP über stdin/stdout (JSON-RPC 2.0, eine Nachricht pro Zeile, nur Tools) – dasselbe Muster
wie `rgrf mcp` und `og-mcp`. Gedacht für den Betreiber: Der Prozess läuft mit der Konfiguration des Containers und
sieht Staff-Daten ohne Anmeldung (wie die CLI); `serve` muss dafür nicht gestoppt werden.

```jsonc
// VS Code (.vscode/mcp.json) oder Claude Desktop – Server per SSH/Docker erreichbar:
{ "servers": { "midgardcp": { "type": "stdio", "command": "docker",
  "args": ["exec", "-i", "midgardcp", "midgardcp", "mcp"] } } }
```

| Tool | Inhalt |
|---|---|
| `cp_realms`, `cp_status` | Realms (Modus, Raten, DB erreichbar), Status jetzt prüfen (Ports, Online, Spitzen; speichert keine Messpunkte) |
| `cp_online`, `cp_rankings`, `cp_castles`, `cp_castle_history`, `cp_market` | wie die öffentlichen Seiten (GMs ausgeblendet, Autotrade getrennt; Händlersuche) |
| `cp_items`, `cp_item`, `cp_monsters`, `cp_monster`, `cp_maps`, `cp_map` | Datenbank mit Drop-Chancen nach Server-Raten, Wer-droppt-was, Client-Beschreibung |
| `cp_accounts`, `cp_account`, `cp_audit` | Staff: Web-Konten, Spielkonten mit Bann-Status/Chars, Audit |
| `cp_game_ban`, `cp_game_unban` | nur mit `--allow-write`, jeder Aufruf `confirm: true` + Grund; GM-Konten abgelehnt; Audit `admin.game_*` mit `details.via = "mcp"` |

**Entfernt (umgesetzt, M8):** `POST <public_url>/mcp` (Streamable HTTP, Spezifikation 2025-06-18, ohne Sitzungen und
SSE) mit `Authorization: Bearer mcp_…` aus Staff → API-Keys; `mcp:read` öffnet die Lese-Tools, `mcp:write` zusätzlich
Ban/Unban (Audit mit Key-Präfix). Fremde `Origin` → 403, unbekannte `MCP-Protocol-Version` → 400, `GET` → 405.

```jsonc
// .vscode/mcp.json – die Seite zeigt das beim Erzeugen fertig ausgefüllt
{ "servers": { "midgardcp": { "type": "http", "url": "https://cp.example.org/mcp",
  "headers": { "Authorization": "Bearer mcp_…" } } } }
```

Die Lese-Tools rufen die Handler der Web-API auf – Prüfungen, Cache und Antworten sind identisch (Test:
`mcp_tools_answer_like_the_api_and_guard_writes` vergleicht `cp_item` mit `/api/v1/realms/hr/items/909`).

