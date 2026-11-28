# 00 – Vision, Leitprinzipien, Korrekturen am Handover

Kennzeichnung (wie bei OdinGuard): **[gemessen]** = selbst gebaut/getestet, **[gelesen]** = aus Code/Doku belegt,
**[vermutet]** = plausibel, nicht geprüft, **[Vorschlag]** = Empfehlung, **[Entscheidung]** = festgelegt.

## 1. Was MidgardCP ist

MidgardCP ist ein freies Web-Control-Panel (**MIT OR Apache-2.0**) für **rAthena**-Server (Renewal und Pre-Renewal),
als moderner Ersatz für FluxCP. Eine einzige Rust-Binary liefert API, Hintergrundjobs und die gebaute React-SPA aus.
Es läuft **ohne** die anderen Werkzeuge des Ökosystems (RustyGRF, OdinGuard, OpenThorPatcher); diese sind optionale
Module (Cargo-Feature und/oder Feature-Flag + API-Key).

Zielgruppen:
1. **Spieler:** ein Web-Konto für alle Realms, Spielkonten anlegen/verknüpfen, Charaktere ansehen, Rankings, Item-/Monster-
   Datenbank, Inbox für Web-Belohnungen, Tickets, Abstimmen (Vote), optional Shop/Spenden.
2. **Betreiber/GMs:** Dashboard, Konten- und Charakterverwaltung, Banns (Konto, IP, optional HWID über OdinGuard), Logs,
   News/Seiten/Downloads, Tickets, Feature-Flags, Theme, API-Keys, Audit-Log.
3. **Werkzeuge:** Patcher (News, Status), Anti-Cheat (Flags, Banns), Discord-Bots über eine versionierte REST-API.

## 2. Leitprinzipien [Entscheidung]

1. **Standalone zuerst.** Jede Funktion, die nicht ausdrücklich „Integration“ heißt, funktioniert mit einem nackten
   rAthena und einer leeren Postgres. Integrationen sind aus, bis der Betreiber sie einschaltet.
2. **rAthena-Schema ist fremdes Eigentum.** Auf rAthena-Tabellen gibt es **nie DDL** (kein `ALTER`, kein `CREATE INDEX`).
   Schreibzugriffe sind eine kleine, aufgezählte Menge von Operationen (siehe [02-rathena-integration.md](02-rathena-integration.md)),
   jede mit Vorbedingungen, Transaktion und Audit-Eintrag. Eigene Tabellen in der Spiel-DB nur **opt-in** und nur mit
   Präfix `midgardcp_`.
3. **Fähigkeiten erkennen statt Version raten.** Beim Start prüft MidgardCP pro Realm das tatsächliche Schema
   (`information_schema`) und schaltet Funktionen danach (z. B. RODEX vorhanden, `enchantgrade`, `vip_time`,
   OdinGuard-Tabellen). FluxCP setzt eine feste Schemaversion voraus und bricht bei Abweichungen mit SQL-Fehlern.
4. **Sicher ab Werk.** Kein offenes `/install`, sondern ein einmaliges Setup-Token im Log; Argon2id für Web-Passwörter;
   Sessions serverseitig; CSRF-Schutz; Rate-Limits; jede Admin-Aktion im Audit-Log; Geheimnisse nie in der Datenbank im
   Klartext, wo vermeidbar.
5. **Ein Container, kein Cron.** Hintergrundaufgaben (Rankings, Status, Vote-Auswertung, Aufräumen, Asset-Import) laufen
   im internen Tokio-Scheduler. Kein PHP, kein Node zur Laufzeit.
6. **Dupe-sicher by design.** Zustellungen ins Spiel gehen über **RODEX-Post** (Anhänge lädt und löscht der Server
   selbst aus SQL, auch bei eingeloggten Spielern), mit Beleg-Tabelle, Zustell-ID, Tombstone-Fencing und Rückruf vor dem Ablauf.
   Realms ohne RODEX nutzen den Zustellweg `claim` (Kurier-NPC, höchstens einmal). Direkte Inventar-/Lager-/Cash-Point-
   Schreibzugriffe gibt es in v1 nicht. Siehe
   [02-rathena-integration.md §4–5](02-rathena-integration.md).
7. **Keine Hotlinks.** Item-Icons, Mob-Sprites, Karten und Charaktervorschauen kommen aus dem eigenen Asset-Speicher.
8. **Messen statt vermuten.** Wie bei RustyGRF: jede Annahme über rAthena-Verhalten wird an einem echten Server
   (Referenz-Fork HR/M-LR lokal in Docker) bestätigt und in den Docs mit Datum eingetragen.
9. **Kein P2W-Zwang.** Shop, Spenden, Cash-Points und Vote sind Module mit Feature-Flags; aus = unsichtbar (keine leeren
   Menüpunkte, keine Routen, keine API-Endpunkte).

## 3. Nicht-Ziele (vorerst)

- Kein Ersatz für rAthenas eigenen `web-server` (Emblem-/Client-Einstellungen). MidgardCP liest dessen Tabellen
  (`guild_emblems`) höchstens.
- Kein Hercules-/rAthena-Fork-übergreifender Anspruch in v1. Hercules hat ein anderes Schema; später prüfbar, wenn die
  Schema-Erkennung steht.
- Kein Multi-Tenant-SaaS (ein Deployment = ein Betreiber mit beliebig vielen Realms).
- Kein Ingame-Echtzeitzugriff über Server-Pakete (MidgardCP spricht nur SQL und optional TCP-Ports für den Status).

## 4. Korrekturen und Präzisierungen am Handover-Prompt

| # | Handover sagt | Befund | Folge |
|---|---|---|---|
| K1 | „Unterstützung aller rAthena-Passwort-Hashes (Bcrypt, SHA256, MD5, Plaintext)“ | `login.user_pass` ist `varchar(32)`; rAthena kennt nur Klartext oder MD5 (`use_MD5_passwords`) **[gelesen: `sql-files/main.sql`, `src/login/account.cpp`]**. Beide Realms: `use_MD5_passwords: yes` über `conf/import/login_conf.txt` **[gelesen]**. | Spielkonten: **Klartext und MD5** pro Realm. Bcrypt/SHA256 nur als Erweiterungspunkt (Trait `GamePasswordScheme`) für gepatchte Server. Web-Konten: Argon2id. |
| K2 | Online-Status-Check (implizit `login.state`) | `login.state` ist der Bann-/Sperrstatus, nicht „online“. Online steht in `char.online` **[gelesen: `main.sql` Z. 267]**. | Online-Prüfung = `EXISTS(SELECT 1 FROM char WHERE account_id=? AND online<>0)`. |
| K3 | Escrow schreibt „Kafra Storage oder Inventar“ mit `SELECT … FOR UPDATE` | Row-Locks schützen nur gegen andere SQL-Schreiber, nicht gegen den Map-Server, der Lager/Inventar im RAM hält und beim Speichern überschreibt. RODEX lädt das Postfach dagegen bei jedem Öffnen aus SQL und liest Anhänge beim Abholen aus der DB (`int_mail.cpp`: `mail_fromsql`, `mapif_Mail_getattach` → `mail_loadmessage`) **[gelesen]**. | Zustellung nur über **RODEX** mit Beleg-Tabelle und Rückruf. Zusätzlich sind `inventory`/`storage`/`acc_reg_num` im Referenzschema **MyISAM** (keine Transaktion) und eine Offline-Prüfung ist keine Sperre → direkte Lager-/Inventar-Schreibzugriffe entfallen in v1 (Review 2026-11-25). |
| K4 | Cash-Points direkt gutschreiben | `#CASHPOINTS` liegt in `acc_reg_num` (MyISAM) und wird bei eingeloggtem Konto im Map-Server gehalten **[gelesen]**. | **Bestätigt:** Käufe ändern `sd->cashPoints`, gespeichert wird der absolute Wert (`inter.cpp`). Kein Direktschreiben; stattdessen Gutschein-Items per RODEX (Item-Script `#CASHPOINTS += n`). |
| K5 | Datenbanken `ragnarok_midrate`, `ragnarok_hr` | Beim Betreiber heißt die DB in beiden Realms `ragnarok`, aber auf **getrennten MariaDB-Instanzen** mit getrennten Login-Servern **[gelesen: `docker-compose.easypanel.yml` beider Realms]**. | Realm = eigener Verbindungsstring (Host, Port, DB, User). Kein Bezug auf DB-Namen im Code. |
| K6 | „rAthena YAML direkt aus gemountetem Verzeichnis“ | Die Realm-Daten (`db/`, `conf/`) stecken im Image der Realm-Stacks (aus Git gebaut), nicht in einem Volume **[gelesen: `deploy/README.md`]**. | Realm-Datenquelle abstrahieren: `dir` (Mount), `git` (Repo+Branch+Pfad, Sync-Job), `upload` (ZIP). |
| K7 | OdinGuard-API „empfängt Flags, Crash-Dumps, HWID“ | OdinGuard hat **keine** HTTP-API und keine Webhooks; es schreibt `og_client`, `og_component`, `og_ban`, `og_event`, `og_flag` in die Spiel-DB **[gelesen: `server/src/common/odinguard.cpp` `og_sql_ddl`]**. Crash-Dumps bleiben im Client-Ordner. | Integration v1 = **DB als Vertrag** (lesen + `og_ban` schreiben). Crash-Upload und Konto-HWID-Lock brauchen Änderungen an OdinGuard (siehe [07-ecosystem.md](07-ecosystem.md)). |
| K8 | Patcher-API mit News/Status/One-Time-Launch-Tokens | OpenThorPatcher liest eine **signierte** `patchlist.json` (Ed25519) mit `news`, `changelog`, `servers`; `news_url` zeigt eine Webseite **im** Patcher **[gelesen: `docs/FORMATS.md`, `THEMES.md`]**. Launch-Tokens bräuchten Patcher **und** Login-Server-Patch. | v1: MidgardCP liefert eine Launcher-Seite für `news_url` und eine JSON-API, die der Patch Maker beim Veröffentlichen übernehmen kann. Launch-Tokens erst nach Design mit OdinGuard-Login-Modul (Roadmap M9). |
| K9 | `easypanel.json` | Easypanel deployt Compose-Dateien oder Images; ein Standard-`easypanel.json` ist nicht belegt **[vermutet]**. | Liefern: `docker-compose.easypanel.yml` (Muster wie bei Referenz-Fork) + Anleitung; Easypanel-Template (Schema der Template-Sammlung) als spätere Option. |
