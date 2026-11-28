# 02 – rAthena-Integration (Datenvertrag)

Dieses Dokument ist der **Vertrag** zwischen MidgardCP und einer rAthena-Datenbank. Jede Lese- und Schreiboperation auf
Spieltabellen steht hier; Code, der etwas anderes tut, ist ein Fehler.

Referenzstand: rAthena `master` (Stand 2026-11), lokal ein Pre-Renewal-Fork mit zwei Realms (Referenzserver).

## 1. Verbindung und Rechte

Pro Realm zwei MariaDB-Benutzer **[Vorschlag]**, Vorlage in `companion/sql/grants.sql`:

| Benutzer | Rechte | Zweck |
|---|---|---|
| `midgard_ro` | `SELECT` auf Haupt- und Log-DB | alles Lesende, auch Schema-Erkennung (`information_schema` sieht nur erlaubte Tabellen) |
| `midgard_rw` | `INSERT` auf `login`; `INSERT, DELETE` auf `mail`, `mail_attachments` (nur bei `rodex`); `UPDATE` auf `login` (Passwort, E-Mail, `state`, `unban_time`, `group_id`), `char` (Position, Slot, Look); `INSERT, DELETE` auf `ipbanlist`, `og_ban`; `UPDATE og_flag`; `SELECT, INSERT, UPDATE` auf `midgardcp_%` | aufgezählte Schreib-Operationen |

`realm probe` prüft mit `SHOW GRANTS`, ob die Rechte passen, und meldet fehlende/zu weite Rechte (Warnung bei `ALL`).

## 2. Schema-Erkennung (Fähigkeiten)

Beim Start und alle 10 min: `information_schema.COLUMNS` der Realm-DB lesen → `RealmCapabilities`:

| Fähigkeit | Erkennung | Wirkung |
|---|---|---|
| `rodex` | Tabellen `mail`, `mail_attachments` (InnoDB) mit `option_id0`, `type` | RODEX-Zustellung erlaubt; Anhangszahl und Textlänge aus `packetver` der Realm-Config (§5.1) |
| `engines` | `information_schema.TABLES.ENGINE` je Tabelle | Operationen mit Mehrtabellen-Atomarität nur auf InnoDB |
| `receipt` | Tabelle `midgardcp_receipt` (InnoDB) | automatische Zustellung mit Abgleich |
| `claim` | Tabelle `midgardcp_claim` (InnoDB) | Zustellweg `claim` (Kurier-NPC) |
| `enchantgrade` | Spalte in `inventory`/`storage` | Feld wird geschrieben/angezeigt |
| `random_options` | `option_id0..4` | Anzeige und Zustellung mit Optionen |
| `vip` | `login.vip_time` | VIP-Anzeige |
| `web_tables` | `guild_emblems` | Gildenembleme aus DB statt Datei |
| `clan`, `achievement`, `homunculus` … | Tabelle vorhanden | Seiten/Rankings aktivierbar |
| `odinguard` | `og_client`, `og_ban`, `og_event`, `og_flag` | OdinGuard-Modul aktivierbar |
| `logs.*` | Tabellen in Log-DB (`picklog`, `mvplog`, `zenylog`, `cashlog`, `chatlog`, `atcommandlog`, `loginlog`, `branchlog`, `npclog`, `feedinglog`) | Log-Viewer je Tabelle; leer = Hinweis „log_* in log_athena.conf aus“ |

Unbekannte Zusatzspalten stören nicht (nur benannte Spalten werden gelesen, nie `SELECT *`).
Fehlt eine **Pflichtspalte**, wird der Realm als `degraded` markiert, mit genauer Meldung im Admin-Dashboard.

## 3. Lesemodelle

| Bereich | Tabellen | Hinweise |
|---|---|---|
| Konto | `login` | nie `user_pass` an das Frontend; `state` ≠ 0 = gesperrt; `unban_time` |
| Charaktere | `char`, `guild`, `guild_member`, `party` | Online = `char.online <> 0` **[gelesen]** |
| Ausrüstung/Inventar | `inventory`, `cart_inventory`, `storage`, `guild_storage` | `equip`-Bitmaske → Slot; Karten `card0..3` (Sonderfälle: geschmiedete/benannte Items `card0 = 0x00FF/0x00FE/0xFF00`) |
| Rankings | `char` (base/job level+exp, zeny, fame), `guild` (level, exp, average_lv), `mvplog`, Char-Variablen (`char_reg_num`, frei konfigurierbar z. B. `PvPKills`) | Rankings gecacht (Standard 5 min), GMs (`login.group_id ≥ gm_group_min`) ausgefiltert. **[gelesen]** Variablennamen vergleicht rAthena ohne Groß/Klein und speichert die zuerst gesehene Schreibweise (`add_str`, script.cpp), `char_reg_num.key` ist aber binär → Vergleich ohne Groß/Klein. `mvplog` füllt sich nur mit `log_mvpdrop: yes` (Standard **no**, Referenzserver: aus) – MidgardCP liest das aus `conf/log_athena.conf` und zeigt dann „nicht verfügbar“. PvP: rAthena speichert keine Kills → `companion/npc/midgardcp_pvp.txt` (`OnPCKillEvent`, `killedrid` = Konto des Opfers, pc.cpp `pc_dead`) |
| Online, Autotrade | `char.online`, `vendings.autotrade`, `buyingstores.autotrade` | Autotrade-Chars bleiben `online = 1`. Nach einem Map-Server-Absturz bleiben `online`-Flags stehen, bis der Char-Server neu startet → bei geschlossenem Map-Port zählt MidgardCP 0 |
| WoE | `guild_castle` + YAML `castle_db` + Realm-Config (Zeiten) | Zeiten stehen in NPC-Scripts, nicht in DB → im Admin-UI pflegen, optional aus `agit_controller.txt` vorbefüllen |
| Handel | `vendings`, `vending_items`, `buyingstores`, `buyingstore_items` | Händlersuche; Shop-Titel sind Spielereingaben → **immer escapen** (vgl. FluxCP GHSA-xvqv-25vf-88g4) |
| Logs | Log-DB | nur Admin, paginiert, Filter serverseitig, Zeitraum-Pflicht bei großen Tabellen |
| OdinGuard | `og_*` | siehe [07-ecosystem.md](07-ecosystem.md) |

Pagination immer serverseitig (Keyset-Pagination, wo Indizes passen). Große Listen (Lager mit 600+ Items) werden
virtualisiert gerendert (FluxCP-Issue #267).

## 4. Aufgezählte Schreib-Operationen

Jede Operation: eigener Typ in `midgard-rathena::ops`, Vorbedingungen, Audit-Eintrag in Postgres, Test gegen echtes
rAthena-Schema (testcontainers).

**Wichtig – Tabellen-Engines [gelesen: `sql-files/main.sql`]:** `login`, `char`, `inventory`, `storage` und
`acc_reg_num` sind im Referenzschema **MyISAM** (keine Transaktionen, `ROLLBACK` wirkt nicht), `mail` und
`mail_attachments` sind **InnoDB**. Die Schema-Erkennung liest deshalb auch `information_schema.TABLES.ENGINE`; jede
Operation, die Atomarität über mehrere Tabellen braucht, ist nur erlaubt, wenn **alle** beteiligten Tabellen InnoDB sind.
Einzeilige Operationen auf MyISAM sind als einzelnes, bedingtes Statement formuliert (`UPDATE … WHERE … AND online = 0`).

| Op | SQL | Vorbedingung |
|---|---|---|
| `CreateGameAccount` | `INSERT login (userid, user_pass, sex, email, group_id=0, birthdate)` | `userid` frei (4–23 Zeichen, rAthena-Regeln), Passwort nach Realm-Schema, Limit Konten je Master |
| `ChangeGamePassword` | `UPDATE login SET user_pass` | Konto gehört Master; alle Chars offline **[Vorschlag]** |
| `ChangeGameEmail` | `UPDATE login SET email` | wie oben |
| `ResetPosition` | `UPDATE char SET last_map/last_x/last_y = save_* WHERE char_id=? AND account_id=? AND online=0` | Char offline (Grenze: ein Spieler in der Char-Auswahl hat `online = 0`, der Char-Server hält die Daten im Cache → im Zweifel wirkt der Reset erst nach dem nächsten Logout; geringe Auswirkung, im UI erklärt) |
| `ResetLook` | `UPDATE char SET hair, hair_color, clothes_color, … = 0 WHERE … AND online=0` | wie oben |
| `ChangeSlot` | `UPDATE char SET char_num` (Tausch zweier Chars) | alle Chars des Kontos offline |
| `DeliverRodex` | `INSERT midgardcp_receipt` + `INSERT mail` + `INSERT mail_attachments` in **einer InnoDB-Transaktion** | Fähigkeit `rodex` + `receipt`; Ziel-Char existiert und gehört Master; Postfach nicht voll (§5.5) |
| `DeliverClaim` | `INSERT midgardcp_receipt` + `INSERT midgardcp_claim` in einer InnoDB-Transaktion | Fähigkeit `claim` + `receipt`; Konto gehört Master |
| `RecallRodex` | `DELETE FROM mail WHERE id=? AND dest_id=? AND EXISTS (SELECT 1 FROM mail_attachments WHERE id=?)` (Anhänge folgen per `ON DELETE CASCADE`) | Mail nicht abgeholt; vor Ablauf (§5.3) |
| `BanAccount` / `Unban` | `UPDATE login SET state=5 / unban_time` | Admin-Recht; Grund Pflicht |
| `IpBan` | `INSERT/DELETE ipbanlist` | Admin-Recht |
| `HwidBan` | `INSERT/DELETE og_ban` | Fähigkeit `odinguard` |
| `KickOnline` | `INSERT og_command (account_id|unique_id, 'kick', arg, issued_by)` | Fähigkeit `odinguard_commands`; der Map-Server, der den Spieler hat, führt ihn höchstens einmal aus (OdinGuard O6) |

**In v1 bewusst nicht vorhanden** (Review 2026-11-25): direkte Schreibzugriffe auf `inventory`, `storage` und
`acc_reg_num` (`#CASHPOINTS`). Gründe [gelesen]: (1) MyISAM, keine Atomarität mit einem Beleg; (2) eine Offline-Prüfung
ist keine Sperre – loggt der Spieler danach ein, löscht `char_memitemdata_to_sql` (`char.cpp` ~687–695) fehlende
Item-Zeilen beim Speichern; (3) Cash-Points werden in `sd->cashPoints` geladen (`pc.cpp` ~2400), Käufe ändern diesen
Wert, und das Speichern schreibt den **absoluten** Wert zurück (`inter.cpp` ~625–630) – eine externe Gutschrift kann
überschrieben werden, und eine spätere Kontrolle kann Überschreiben nicht von Ausgeben unterscheiden.
Später möglich nur mit einem vom Server koordinierten Protokoll (z. B. Server-Modul) oder im Wartungsmodus (alle
Server-Prozesse nachweislich gestoppt).

**Cash-Points ohne Direktschreiben:** Gutscheine als Items, zugestellt per RODEX. Der Betreiber legt in
`db/import/item_db.yml` Gutschein-Items an (Vorlage `companion/item_db_vouchers.yml`), deren Script
`#CASHPOINTS += <n>` ausführt; Benutzung im Spiel = Gutschrift durch den Server selbst.

**Nie:** Löschen von Charakteren, Ändern von Level/Stats/Zeny, Schreiben in `guild_storage`, `cart_inventory`.
Admin-„Item geben“ läuft ebenfalls über die Inbox/RODEX.

## 5. Zustellung (Escrow → Spiel)

### 5.1 RODEX – was der Server tut [gelesen, Referenz-Fork (HR) `4e397ad45`]
- Der Map-Server cached das Postfach in `sd->mail.inbox`; neu aus SQL geladen wird bei `mail.changed` oder bei einer
  ausdrücklichen Aktualisierung (Pakete `0x9ef`/`0xac1`, `clif.cpp` ~16668–16678). Ein direkter SQL-Insert setzt
  `mail.changed` nicht (`intif.cpp` ~2641–2648) → **sichtbar erst nach Aktualisieren im Postfach oder Relog**. Das ist
  keine fehlgeschlagene Zustellung; das UI sagt es dem Spieler. M1 misst „Öffnen“ und „Aktualisieren“ getrennt.
- Abholen: `mail_loadmessage` lädt aus SQL, prüft `dest_id == char_id` (`send_id = 0` ist erlaubt), löscht danach die
  Anhänge (`int_mail.cpp` ~379–408). Doppelabholung verhindert der Server.
- `MAIL_MAX_INBOX = 30`: geladen werden nur die 30 ältesten Mails mit `status < 3` (`int_mail.cpp` ~37–45).
- Anhänge und Längen hängen von PACKETVER ab (`mmo.hpp` ~188–197): **< 20150513: 1 Anhang, Text 200**; ab 20150513:
  5 Anhänge, Text 500; Titel immer ≤ 40 (`MAIL_TITLE_LENGTH`). Die Realm-Config **muss** `packetver` enthalten;
  unbekannt = RODEX aus. (Ein Insert von 5 Anhängen auf einem 1-Anhang-Server würde beim Abholen alle löschen.)
- `mail.type`: 0 = normal, 1 = Account-Mail, 2 = zurückgeschickt (`mmo.hpp` ~639–643) → Belohnungen `type = 0`.
- **Ablauf:** Vom Server stammende Mails (`send_id = 0`) werden nach `mail_return_days` (Standard 15) samt Anhängen
  **gelöscht**, nicht zurückgeschickt (`int_mail.cpp` ~247–255, ~519–526; `char_athena.conf` 287/293).

Felder: `send_name` = Absender (Config, ≤ 23), `send_id = 0`, `dest_id`, `dest_name`, `title` ≤ 40, `message` ≤ 200/500
(mit Kurzreferenz `[MCP:…]` nur zur Anzeige, **nicht** als Idempotenznachweis), `time = UNIX_TIMESTAMP()`, `status = 0`,
`zeny = 0`, `type = 0`; Anhänge mit `unique_id = 0` (der Map-Server vergibt beim Laden, `pc_generate_unique_id`).

### 5.2 Beleg-Tabelle (Pflicht für automatische Zustellung)
`midgardcp_receipt` (InnoDB, in der Realm-DB, einmalig vom Betreiber angelegt, SQL in `companion/sql/`):
`delivery_id BINARY(16) PRIMARY KEY, escrow_item_id BINARY(16), mail_id BIGINT UNSIGNED, char_id INT UNSIGNED,
created_at DATETIME, state ENUM('sent','received','recalled','void')`. Wird in **derselben** InnoDB-Transaktion wie
`mail`/`mail_attachments` geschrieben, und zwar **zuerst**: Schlägt der Insert wegen doppeltem Schlüssel fehl, werden
keine Mail-Zeilen geschrieben.
Ohne Beleg-Tabelle: RODEX nur mit manueller Bestätigung jeder unklaren Zustellung (`needs_review`), nie automatische
Wiederholung. (Ein Marker im Mailtext reicht nicht: der Spieler kann die Mail nach dem Abholen löschen, der Ablauf löscht
sie ebenfalls.)

### 5.3 Ablauf einer Zustellung (Postgres ↔ MariaDB)
Es gibt keine verteilte Transaktion; Korrektheit kommt aus der **Zustell-ID je Anspruch**, dem Beleg in derselben InnoDB-Transaktion und dem Tombstone-Fencing (Schritt 4).

1. **Anspruch (PG):** `UPDATE escrow_item SET state='delivering', delivery_id = $new,
   realm_id=$r, char_id=$c, lease_until = now()+'2 min', lease_token=$t WHERE id=$id AND account_id=$me AND
   state='pending'` – genau **eine** betroffene Zeile, sonst Abbruch (verhindert parallele Ansprüche). Ab hier sind
   Realm, Empfänger und Inhalt **unveränderlich**; Versuche stehen getrennt in `delivery_attempt`.
2. **Schreiben (MariaDB, eine InnoDB-Tx):** Beleg einfügen (Duplikat → kein weiteres Schreiben, weiter mit 3), Mail +
   Anhänge einfügen. Bündel mit mehr Items als Anhänge pro Mail → mehrere Mails mit abgeleiteten Kind-IDs
   (`delivery_id ‖ n`), alle in derselben Tx.
3. **Abschluss (PG):** `state='in_game'` nur wenn `lease_token` noch passt, sonst nur Beleg-Abgleich.
4. **Abgleich-Job (Fencing):** Einträge `delivering` mit abgelaufener Lease → in der Ziel-Realm-DB einen **Tombstone**
   `INSERT midgardcp_receipt (delivery_id, state) VALUES ($id, 'void')` versuchen. Gelingt er, kann ein pausierter alter
   Arbeiter mit dieser `delivery_id` nie mehr schreiben (sein Beleg-Insert scheitert) → `pending`; der nächste Anspruch
   bekommt eine **neue** `delivery_id` und darf ein anderes Ziel wählen. Scheitert er (Beleg `sent` existiert) →
   `in_game`. So schützt der Beleg auch bei Realm-Wechsel, obwohl jede Realm-DB ihren eigenen Schlüsselraum hat.
5. **Verfolgung:** Job prüft `in_game`-Einträge: Anhänge weg, Mail da/weg → `received`; vor Ablauf (Standard: 24 h vor
   `time + mail_return_days`) → `RecallRodex` (atomar: löscht nur, wenn Anhänge noch da sind) → zurück in die Inbox
   (`pending`, mit neuer Zustell-ID) und Hinweis an den Spieler. Ist `mail_return_days = 0` (nie löschen), entfällt der
   Rückruf.
   **Rückruf nur bei Offline-Empfänger [gelesen 2026-11-25]:** Beim Abholen liest der Char-Server die Anhänge ohne Sperre
   (`mail_loadmessage`), gibt sie aus und löscht sie erst danach (`mail_DeleteAttach`). Ein Rückruf in diesem Fenster
   würde verdoppeln. Abholen geht nur mit eingeloggtem Char, daher prüft der Rückruf in derselben Transaktion
   `char.online = 0` und versucht es sonst später. Restrisiko: ein Login + Postfach-Öffnen + Abholen innerhalb der
   Millisekunden zwischen Prüfung und `DELETE` – praktisch ausgeschlossen. Bleibt der Char bis zum Ablauf ständig online
   (z. B. `@autotrade`), löscht rAthena die Mail selbst; MidgardCP warnt in der letzten Stunde und setzt den Eintrag
   danach auf `needs_review`.
6. **Verschwundene Mail deuten [gelesen 2026-11-25]:** Spieler können eine Mail mit Anhängen nicht löschen
   (`clif_parse_Mail_delete`). Fehlt die Mail **vor** dem Ablaufdatum und der Char existiert → abgeholt (`received`).
   Fehlt sie nach dem Ablauf oder ist der Char gelöscht → `needs_review` (rAthena löscht dabei die Items mit).

**v1: ein Escrow-Eintrag = ein Item-Stapel = eine Mail mit einem Anhang bzw. eine Claim-Zeile.** Bündel (Shop) werden beim
Anlegen in Einträge zerlegt; das hält Rückruf und Teil-Abholung einfach.

Zustände `escrow_item`: `pending → delivering → in_game → received`, Nebenwege `recalled → pending`, `needs_review`,
`revoked`, `expired` (Escrow-eigener Ablauf, nicht der der Mail).
Tests (M1-Spike, siehe Roadmap): gleichzeitige Ansprüche, Arbeiter pausiert und läuft nach dem Abgleich weiter,
Absturz zwischen jedem Schritt, abgeholte und gelöschte Mail, Rückruf während der Spieler abholt.

**Abgebrochene Futures [gemessen 2026-11-26, Chaos-Test]:** Das Fencing setzt voraus, dass ein gemeldeter Schritt auch
wirklich festgeschrieben ist. sqlx 0.9 erhöht die Transaktionstiefe erst nach der Antwort auf `BEGIN`; wird ein Future
genau dazwischen abgebrochen, bleibt auf der Verbindung eine Transaktion offen, von der sqlx nichts weiß. Der nächste
Nutzer aus dem Pool schreibt dann hinein – im Chaos-Test meldete so ein Tombstone „voided“, wurde später zurückgerollt,
ein verspäteter Arbeiter schrieb doch, und die Inbox gab das Item wieder frei (2 von 1 000 Läufen, mögliches Duplikat).
Gegenmaßnahmen: (1) Jede Verbindung wird beim Herausgeben aus dem Pool geprüft – MariaDB `ROLLBACK`, Postgres
`now() = statement_timestamp()` im einfachen Protokoll, sonst wird sie verworfen (`midgard_rathena::pool::pool_options`,
`midgard_store::pool_options`). (2) HTTP-Handler laufen in einem eigenen Task zu Ende, auch wenn der Browser die
Verbindung schließt oder die Anfrage in den Timeout läuft. (3) Realm-Verbindungen haben ein serverseitiges
`wait_timeout` (600 s): sqlx wartet beim Zurückgeben einer aus dem Takt geratenen Verbindung sonst ewig auf eine Antwort,
und der Pool-Platz wäre für immer verloren. Test `a_hidden_transaction_does_not_swallow_the_next_write` (schlägt ohne (1)
für beide Datenbanken fehl) und der Chaos-Test (`crates/midgard-delivery/tests/chaos.rs`).

### 5.4 Zustellweg `claim` (Realms ohne RODEX, z. B. Referenzserver)
Manche Server nutzen RODEX nicht (Referenzserver: laut Inhaber aus; serverseitig fand sich keine Abschaltung, vermutlich im
Client). Für sie gibt es den Zustellweg **`claim`**: ein mitgeliefertes NPC-Script (`companion/npc/midgardcp_courier.txt`,
„Midgard-Kurier“) gibt Lieferungen im Spiel aus. Wahl je Realm: `delivery = "rodex" | "claim"`.

- Tabelle `midgardcp_claim` (InnoDB): `id`, `delivery_id`, `account_id`, `kind` (`item`|`cash`), `nameid`, `amount`,
  `refine`, `identify`, `card0..3`, `option_*` (für `getitem3`), `bound`, `state ENUM('open','claimed','void')`,
  `claimed_char_id`, `claimed_at`. MidgardCP schreibt Beleg + Claim-Zeilen in **einer** InnoDB-Transaktion (Fencing und
  Abgleich wie §5.3).
- Ablauf im NPC je Zeile: Platz/Gewicht prüfen (`checkweight2`) → `UPDATE midgardcp_claim SET state='claimed',
  claimed_char_id=…, claimed_at=NOW() WHERE id=… AND state='open'` → **`SELECT ROW_COUNT()`** (eigene Abfrage; `query_sql`
  liefert bei UPDATE keine betroffenen Zeilen, `script.cpp` ~18149–18161 **[gelesen, Review]**) → nur bei 1 ausgeben
  (`getitem3`, bzw. `#CASHPOINTS += amount` bei `kind = cash`).
- **Semantik ehrlich benannt: höchstens einmal.** Stürzt der Map-Server zwischen Markierung und dem nächsten Speichern ab,
  ist die Ausgabe verloren – dieselbe Grenze hat rAthena beim Abholen von RODEX-Anhängen. Doppelte Ausgabe ist
  ausgeschlossen (bedingtes UPDATE). Verlust-Meldungen der Spieler prüft der Admin über `claimed_at` + Map-Server-Log.
- Kein Ablauf: Claims verfallen nicht. Rückruf (z. B. Realm wechseln): `UPDATE … SET state='void' WHERE delivery_id=? AND
  state='open'` (atomar).
- **Gemessen (2026-11-26, Referenz-Fork HR, `scripts/check-companion-npc.sh`):** `query_sql` nutzt eine Verbindung
  (`qsmysql_handle`, `script.cpp`) und Scripts laufen nacheinander; der Test-NPC (`scripts/npc-tests/`) bekommt im echten
  Map-Server für das erste bedingte UPDATE `ROW_COUNT() = 1`, für das zweite `0`. Umgesetzt in
  `companion/npc/midgardcp_courier.txt`: Liste (max. 100 offene Zeilen), `checkweight` je Zeile, Ausgabe mit
  `getitem2`/`getitembound2` (diese rAthena-Version verlangt bei `getitem3` Options-Arrays), Cash über `#CASHPOINTS`,
  Hinweis beim Login. Nicht gemessen (braucht einen Client): Ausgabe an einen eingeloggten Char.
- **M1 messen:** Läuft `query_sql` des Scripts über **eine** Verbindung (sonst ist `ROW_COUNT()` falsch)? Blockiert ein
  langsamer Query den Map-Server spürbar (synchron)? Hinweis beim Login (`OnPCLoginEvent`: „N Lieferungen beim Kurier“).
- Cash-Points brauchen hier keine Gutschein-Items; Gutscheine bleiben die Variante für RODEX-Realms.

### 5.5 Vorbedingungen und Item-Validierung
**Umgesetzt (2026-11-26):** vor dem Anspruch prüft der Server das Item gegen die Item-DB des Ziel-Realms (`nameid`
bekannt, Weapon/Armor/PetEgg/PetArmor/ShadowGear nur einzeln, Veredelung nur bei `Refineable`), Staff-Geschenke gegen
mindestens einen Realm. Ohne geladene Realm-Daten greifen nur die Mengen-Grenzen der Zustellung.
- Postfach: `COUNT(*) FROM mail WHERE dest_id=? AND status < 3` + Anzahl neuer Mails ≤ 30 − Reserve (Standard 5);
  sonst bleibt der Eintrag `pending` mit Hinweis „Postfach im Spiel leeren“.
- `amount` 1–30 000 (`MAX_AMOUNT`; `struct item.amount` ist 16 Bit, größere Stapel verwirft der Map-Server nach dem
  Löschen des Anhangs) **[umgesetzt]**; `nameid` existiert im YAML-Cache des Ziel-Realms; Stapelbarkeit (Equip/Pet/Egg nicht stapelbar → `amount = 1` je
  Anhang); `refine` ≤ Max des Items; Karten nur in Slots ≤ `Slots`; `bound` aus dem Item-Template **[Vorschlag]**.

## 6. Passwörter von Spielkonten

- rAthena: Klartext oder ungesalzenes MD5 (`use_MD5_passwords`), `user_pass varchar(32)` **[gelesen]**. Bei MD5 lehnt der
  Login-Server `passwordencrypt`-Clients ab **[Recherche: `loginclif.cpp`]**.
- MidgardCP: Trait `GamePasswordScheme { hash, verify }`, Implementierungen `Plain`, `Md5`; Realm-Config wählt.
  `realm probe` warnt, wenn das Schema nicht zu den Daten passt (alle `user_pass` 32 Hex-Zeichen → vermutlich MD5).
- Vergleich in konstanter Zeit. Spielpasswörter werden nie geloggt und nie an das Frontend geliefert.
- UI-Hinweis an Betreiber: „Spielpasswörter sind durch rAthena begrenzt (MD5 ohne Salt). Das Web-Konto ist separat mit
  Argon2id und 2FA geschützt.“

## 7. Verknüpfen von Spielkonten mit dem Master-Konto

- **Neu anlegen:** `CreateGameAccount`, Link sofort.
- **Bestehendes verknüpfen:** Spieler gibt `userid` + Passwort ein → Prüfung gegen `login` (Rate-Limit 5/15 min je
  Master und je `userid`) → Link. Ein Spielkonto gehört höchstens einem Master (Unique-Constraint in Postgres).
- **Migration von FluxCP (umgesetzt, M8):** FluxCP hat keine eigenen Web-Konten; Spieler registrieren sich und verknüpfen
  ihr Spielkonto wie oben. Staff → Website → „Umzug von FluxCP“ (nur Administratoren) liest `cp_cmsnews`, `cp_cmspages`
  und `cp_credits` aus der Realm-Datenbank (nur lesend; fehlende Tabellen → „nicht vorhanden“) und übernimmt News und
  Seiten (HTML → Markdown, `src/html2md.rs`; Seiten mit vorhandenem Slug werden übersprungen) sowie Credit-Guthaben: sie
  werden je Spielkonto vorgemerkt und dem Web-Konto gutgeschrieben, das das Spielkonto verknüpft hat – sofort oder beim
  späteren Verknüpfen (Ledger-Schlüssel `fluxcp:<realm>:<Spielkonto>`, also nie doppelt). Text wird als Bytes gelesen:
  gültiges UTF-8 bleibt, sonst Windows-1252 (FluxCP legt `latin1`-Tabellen an, viele Installationen schreiben UTF-8
  hinein). Ein zweiter Lauf übernimmt nur Neues.

## 8. rAthena-YAML und Konfiguration

- Quellen je Realm: `dir` (Mount), `git` (Repo + Branch; flacher Sparse-Checkout von `db/`, `conf/`, `npc/`, `src/config/`, `src/custom/` mit
  dem `git`-Programm, beim Start und alle `interval_minutes` (Standard 15); Token für private Repos nur als HTTP-Header
  über `GIT_CONFIG_*`-Umgebungsvariablen, nie in URL, `.git/config` oder Prozessliste) **[gemessen 2026-11-25: privates
  privates Fork-Repo, Branch des zweiten Realms: 6,2 s erstmals, 1,0 s danach]**, `upload` (ZIP, später).
- Aus `conf/` liest MidgardCP rAthenas eigene Schalter (`import:`-Regeln wie rAthena): `feature.rodex` (Referenz-Fork) und
  `mail_return_days` (Char-Server). `delivery = "rodex"` bei `feature.rodex: off` meldet `realm probe` als Fehler.
- Geladen werden: `db/{re|pre-re}/item_db.yml` (Kopf `ITEM_DB` Version 3, `Footer.Imports` → `item_db_equip.yml`,
  `item_db_usable.yml`, `item_db_etc.yml`) **[gelesen]**, `mob_db.yml` (Version 5; `Drops`, `MvpDrops` mit `Item`, `Rate`,
  `StealProtected`, `RandomOptionGroup`) **[gelesen]**, `db/import/*.yml` (Overlay **feldweise** wie rAthena: ein Import-Eintrag mit gleicher `Id` ändert nur die angegebenen Felder, fehlende bleiben, `itemdb.cpp` ~49–64, ~313–330 **[gelesen, Review]**; Test: Override nur mit `Id` + einem Feld), `castle_db.yml`,
  `job_stats`/`job_db`, `skill_db.yml` (Namen), `item_group_db.yml` (Boxen), `item_randomopt_db.yml`.
- Header-Prüfung (`Type`, `Version`); unbekannte Versionen → Warnung, Laden mit bekannten Feldern.
- **Wie rAthena:** doppelte Schlüssel in einem Eintrag → der erste gilt (rapidyaml `node[key]`; echter Fall: Item 400276
  hat `Trade` zweimal); eine Import-Datei, die sich nicht parsen lässt, wird gemeldet und **übersprungen** (rAthena:
  „Failed to load … database file“, `database.cpp` ~111–118), die Basisdaten bleiben. `yaml check` endet dann mit Exit 2.
  **[gemessen 2026-11-25]**
- **Ausnahme vom feldweisen Overlay: `Drops`/`MvpDrops` in `mob_db`** (`MobDatabase::parseDropNode`): ein Eintrag mit
  `Index` überschreibt genau diesen Platz (`Index` = Länge hängt an, eine Lücke wird ignoriert), ohne `Index` wird
  angehängt, solange Platz ist (`MAX_MOB_DROP` 10, `MAX_MVP_DROP` 3). Echter Fall: Referenz-Fork `db/import/mob_db.yml`
  ändert einzelne Drops von B_EREMES und RANDGRIS **[gemessen 2026-11-26]**.
- **Item-Gruppen** (`db/item_group_db.yml` + Import, `ItemGroupDatabase::parseBodyNode`): Schlüssel ist der Name
  (`IG_` + Name, ohne Groß/Klein), Import mischt: `SubGroups[].Clear` entfernt eine Untergruppe, `List[].Index`
  überschreibt feldweise, `List[].Clear: true` entfernt; ohne `Algorithm` bleibt der alte (neu: `SharedPool`); unbekannte
  Items und Einträge ohne Rate (außer `All`) fallen weg, leere Untergruppen auch. Welche Box welche Gruppe öffnet, steht
  im Item-Script (`getgroupitem` = jede Untergruppe, `getrandgroupitem`/`groupranditem` = eine, Standard 1; Kommentare
  zählen nicht). Chance = `Rate / Summe der Untergruppe` (bei `SharedPool` der Anteil über einen vollen Durchlauf),
  exakt als Anteil statt 1/10000 (BLUEBOX: 1 022 Einträge, Summe 8 327). **[gemessen 2026-11-26: Referenz-Fork Pre-Renewal 62
  Gruppen, 59 Gruppenbefehle, alle aufgelöst; Renewal 2 996 Gruppen, 2 795 Befehle, einer zeigt auf eine Gruppe, die
  rAthena selbst nicht definiert (`IG_R_EP1921_BOSS`)]**
- **Monster-Spawns** (`midgard-yaml::spawns`): Liste der NPC-Dateien wie der Map-Server – erst `conf/map_athena.conf`
  mit Imports (`map`/`delmap`/`npc`/`delnpc`), dann `npc/{re,pre-re}/scripts_main.conf`; jede Datei einmal, `clear`/`all`
  leeren. Geladen sind nur Karten mit Eintrag in `db/map_index.txt` (+ Import; Referenz-Fork listet 1 228 Karten, 3 davon
  ohne Index → 1 225). Jede Datei wie `npc_parsesrcfile` (Kommentare, Script-Körper per Klammerzählung mit Strings
  übersprungen, eine Zeile mit weniger als drei Tab-Feldern beendet die Datei), jeder `monster`/`boss_monster`-Eintrag
  wie `npc_parse_mob` (ID oder AegisName, 1–1000, Verzögerung unter `mob_respawn_time` = 5 s, `mob_spawn_variance`,
  `mob_count_rate`). Zur Laufzeit per Script beschworene Monster sind keine Spawns. **Orakel**
  `scripts/check-spawns.sh`: echter Map-Server mit `dynamic_mobs: no`, ein NPC zählt alle lebenden Monster je Karte
  **[gemessen 2026-11-26: Referenz-Fork Pre-Renewal 555 Dateien, 4 140 Spawn-Zeilen und 41 232 Monster = die Zähler des
  Servers („Spawn sets“, „Mobs Not Cached“), 1 225 Karten gleich, nirgends mehr als lebendig; 459 Monster mehr
  lebendig = Begleiter, die MVPs beim Spawn rufen (Maya → 10 Arclouze, `onspawn`), und Script-Monster]**.
- **WoE-Zeitplan** (`midgard-yaml::woe`): Euphys Controller (NPC `WOE_CONTROL` in einer geladenen NPC-Datei) hält die
  Termine in `$WOE_CONTROL` (`mapreg`, je vier Werte: Tag 0 = Sonntag, Start-/Endstunde, Burg-Bitmaske). **rAthena
  speichert Ganzzahlen mit Wert 0 nicht** – Index 0 (Sonntag) fehlt in `mapreg`, fehlende Indizes sind 0 **[gemessen
  2026-11-26, Dev-DB]**. Bit i = i-ter `Castle("<map>", …)`-Aufruf im `OnInit` (in `if (checkre(0)) { … }` nur
  Renewal, doppelt einmal, höchstens 62); **Orakel** in `scripts/check-spawns.sh` (`getvariableofnpc(.Castles$)`):
  30 Burgen in gleicher Reihenfolge **[gemessen 2026-11-26, Referenz-Fork Pre-Renewal]**. Stunden sind Ortszeit des
  Spielservers → Realm-Option `timezone` (IANA, Standard UTC), Umrechnung mit eingebauter tzdb (`jiff`).
- Modus (`db/re` oder `db/pre-re`): `PRERE` in `src/custom/defines_pre.hpp`, `src/config/core.hpp` oder
  `src/config/renewal.hpp` = Pre-Renewal, sonst Renewal. **Referenz-Fork (HR und M-LR) ist Pre-Renewal**
  (`src/custom/defines_pre.hpp`); `src/custom/` gehört deshalb zum Sparse-Checkout **[gemessen 2026-11-26]**.
- Raten: `conf/battle/drops.conf` + `conf/import/battle_conf.txt` + `conf/import/rates_conf.txt` (Overlay-Regel wie
  rAthena: spätere Zeile gewinnt, `import:` folgen). Drop-Raten wie `mob_drop_ratio_adjust`/`mob_drop_adjust`
  (`mob.cpp`): Typ → `item_rate_{common,heal,use,equip,card}` (+ `_boss`/`_mvp`), `item_rate_treasure` für
  `RaceGroups.Treasure`, MVP-Drops `item_rate_mvp`; Caps `item_drop_*_min/max`; `drop_rateincrease`;
  `item_logarithmic_drops`; `db/mob_item_ratio.yml` (+ Import) ersetzt den Faktor, Ratio 0 entfernt den Drop
  (`midgard-yaml::drops`). Angezeigt wird die Rate ohne Spieler-Boni (VIP, Karten, Renewal-Level-Abzug).
  **Abnahme-Orakel:** `scripts/check-drop-rates.sh` startet den echten Map-Server mit einem NPC, der `getmobdrops`
  für jedes Monster ausgibt, und vergleicht in beide Richtungen; zwei Läufe (Realm-Raten linear; logarithmisch +
  Test-`mob_item_ratio.yml`), unbekannte Config-Schlüssel brechen ab **[gemessen 2026-11-26: Referenz-Fork (HR), Pre-Renewal,
  737 Monster, 4 874 bzw. 4 873 Drops, 0 Abweichungen]**. Grenze: `getmobdrops` liefert nur die normalen Drops; MVP-
  Belohnungen laufen durch denselben Code (`item_rate_mvp`, `item_drop_mvp_*`), sind aber nicht gegen den Server geprüft.
- Reload: bei Datei-Änderung (`notify`) bzw. nach Git-Sync; Cache wird atomar getauscht (`ArcSwap`).
- Kein Zwang zu `use_sql_db: yes` (FluxCP braucht `yaml2sql`-Tabellen, Issues #162, #337, #338, #369).
