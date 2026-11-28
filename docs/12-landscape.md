# 12 – Marktüberblick: FluxCP und andere Panels (Recherche 2026-11-25)

Quellen über `gh api`/`curl` auf github.com; rathena.org (Forum) war nicht erreichbar (403), Vote-Seiten-Specs stammen aus
quelloffenen CMS-Implementierungen und müssen vor M6 an den Originalen geprüft werden.

## 1. FluxCP (https://github.com/rathena/FluxCP)

- LGPL-3.0, PHP ≥ 7.3, letzter Commit 2025-11-03 (#404), seitdem ruhig; 43 offene Issues, 11 PRs.
- **Module:** account (inkl. transfer, changesex, prune), character (view, online, mapstats, resetlook/resetpos, changeslot),
  guild/castle, ranking (character, death, guild, zeny, alchemist, blacksmith, homunculus, mvp), item/monster, vending,
  buyingstore, auction, economy, itemshop, purchase, donate (PayPal IPN), servicedesk, news/pages (TinyMCE), forum,
  logdata (12 Log-Arten), history, cplog, ipban, server status, woe, webcommands, install, captcha.
- **Architektur:** Front-Controller `index.php?module=&action=`, `lib/Flux/*`, Themes und Addons (`addons/<name>/…`),
  eigene `cp_*`-Tabellen **in** den rAthena-DBs, Installer mit `InstallerPassword` (Default `secretpassword`), Cron per
  HTTP mit `?password=` (`donate/update`, `account/prune`).
- **Item-DB** nur aus SQL-Tabellen (`item_db`, `item_db2`, `item_db_re` …) → Server muss `use_sql_db: yes` + `yaml2sql`
  nutzen; Item-Beschreibungen per Import von `itemInfo.lua` in `cp_itemdesc` (UTF-8-Probleme #369, #162).
- **Lieferung von Items:** nicht direkt, sondern Queue + NPC (`cp_redeemlog` + `DonationNPC.txt`; `cp_commands` +
  `web_commands.txt`, Timer alle 2 s, SQL per String-Verkettung im NPC).
- **Sicherheit:**
  - CVE-2025-62797 / GHSA-5w2g-8cqq-r4fr (kritisch): CSRF auf changemail/changepass/transfer; „Fix“ nur SameSite-Cookies.
    https://github.com/rathena/FluxCP/security/advisories/GHSA-5w2g-8cqq-r4fr
  - CVE-2024-45799 / GHSA-xvqv-25vf-88g4: Stored XSS über Vending-Shop-Namen.
  - Issue #416 (2026-03): SQLi in servicedesk, IDOR, Ticket-Spoofing über `$_POST['account_id']`, unbegrenzte Credits
    durch Low-GM, Stored XSS in News/Pages, keine CSRF-Tokens; Fix-PR #423 offen.
  - #148 (seit 2017): „Database queries should use parameter binding“.
- **Schmerzpunkte:** PayPal-IPN (#238, 36 Kommentare; #269; #94), Stripe fehlt (#381), Vote nur per Addon (#251), kein
  Update-Modul (#71), kein dauerhaftes Login (#214), keine API (#155: „better served as an API“), Lager-Ansicht laggt (#267).
- **Addons:** zrenderer-fluxcp-addon, Stripe-/PagSeguro-Donate, VoteForPoints (sanasol, Keinstah), Paymentwall; Themes
  klein (freynix, dark-gaming).

## 2. Andere Panels

| Projekt | Stack / Lizenz | Bemerkenswert |
|---|---|---|
| go-racp (hayakawakaki) | Go, Templ+HTMX, **Postgres für Panel-Zustand**, MariaDB lesend, GPL-3.0, 2026-03 | YAML/Lua direkt gelesen und gecacht, Vending/Markt mit Escrow, Stripe/PayPal/NOWPayments, öffentliche API mit gehashten Keys, Security-Pipeline (CSP, Origin-Check, Session-Hash, HMAC-CSRF), `/healthz` – **nächster Vergleich, Architektur sehr ähnlich** |
| AetherCP (markwillowa) | Laravel 12, Tailwind 4, 2026-11-23 | Escrow-Inbox → Lager/Inventar, Daily Attendance, Live-Rankings, Offline-Prüfung vor Inventar-Schreiben – **gleiche Idee wie der Handover** |
| RxCP | AdonisJS + Nuxt, MIT | „Headless“, seit 2023 still |
| racp (kasper573) | React + Express | liest YAML/Lua, E2E gegen echtes rAthena (Cypress), kein Theming |
| sinaro-cp | Laravel 12 + Livewire, eigene Lizenz | – |
| rscp (Syn9673) | Rust | 2020 aufgegeben |
| CeresCP, ROCP, nodecp, NinjaCP, … | PHP/Node/Next | veraltet oder minimal |

## 3. zrenderer (https://github.com/zhad3/zrenderer)

MIT, D, aktiv (v1.5.0, 2026-04). CLI + HTTP-Server (`POST /render`, Token mit Limits, Port 11011, Docker). Eingaben: job,
gender, head, outfit, headgear (bis 3), garment, weapon, shield, action, frame, headdir, body/head palette. Braucht
entpackte Client-Dateien (`data/sprite`, `data/palette`, `data/imf`, `luafiles514/lua files/datainfo/*`). Spezifikation
der Pfadauflösung: `RESOLVER.md`. Go-Port `ragassets` (Lizenz unklar → nicht übernehmen).

## 4. rAthena-Fakten (master)

- Passwörter: Klartext oder ungesalzenes MD5; kein bcrypt/argon2 im Code; `user_pass varchar(32)`.
- `#CASHPOINTS` in `acc_reg_num` (`pc.hpp` `CASHPOINT_VAR`); online im Map-Server-RAM.
- `char_memitemdata_to_sql` gleicht RAM mit DB ab und löscht fehlende Zeilen → Inserts bei Online-Konto gehen verloren.
- `unique_id = 0` zulässig, Map-Server vergibt beim Laden (`pc_generate_unique_id`).
- `web-server`: nur Client-Dienste (`/charconfig`, `/emblem`, `/MerchantStore`, `/party`, `/userconfig`), keine Panel-API.
- `use_sql_db: no` ist Standard → YAML ist die Quelle.

## 5. Zahlungen und Vote

- Stripe: Webhook-Signatur (`Stripe-Signature`, Rohkörper), schnell 2xx, Wiederholungen bis 3 Tage → Idempotenz.
- PayPal: Orders v2 + `verify-webhook-signature`; IPN nicht mehr verwenden (Deprecation-Aussage nicht verifiziert).
- BTCPay: `BTCPay-Sig: sha256=HMAC(secret, body)`; NOWPayments: HMAC-SHA512 über sortiertes JSON, IP-Allowlist.
  **Geprüft 2026-11-27** (BTCPay: OpenAPI und Quelltext v2.4.7, Store-Pfad `/api/v1/stores/{store}/invoices/{id}`
  gilt in 1.x und 2.x; NOWPayments: Postman-Doku, Node-Beispiel als Testvektor). Umgesetzt ohne IP-Liste: Signatur
  plus Abruf über die API genügt.
- Vote-Seiten, **geprüft 2026-11-26 an den Originalseiten:**
  - GTop100 (gtop100.com/test/pingback): Vote-Link `…/sitedetails-ID?vote=1&pingUsername=NAME` (nur A–Z, 0–9);
    Pingback als Formular (`VoterIP`, `Successful` 0 = gezählt, `Reason`, `pingUsername`, `pingbackkey`) oder JSON
    (`{siteid, pingbackkey, Common: [[{pb_id},{ip},{success},{reason},{pb_name}], …]}`, bis 50 Votes); Antwort 200–204;
    Ports 80, 443, 2000–6000.
  - TopG (topg.org/postback-help): Vote-Link `/server-ID-NAME` oder `?p=NAME`; Callback `GET ?p_resp=NAME&ip=IP` nur bei
    gezähltem Vote, von **145.239.130.28**, User-Agent „TopG.org Postback“, Wiederholung nach 5 und 10 min, keine
    Redirects, 5 s Timeout.
  - Xtremetop100, Top100Arena: keine öffentliche Doku erreichbar (Top100Arena blockt per Cloudflare). Zweite Hand
    (UCVS, github.com/leonorpw/ucvs, Stand 2021): Xtremetop100 Vote-Link `in.php?site=ID&postback=NAME`, Callback-Feld
    `custom` (Premium nötig); Top100Arena Vote-Link `in.asp?id=ID&incentive=NAME`, Callback-Feld `postback` (an die
    Postback-URL `?postback=` anhängen). Die IP-Listen in UCVS sind veraltet (TopG dort 192.99.101.31) → keine fest
    eingebauten IPs außer der dokumentierten von TopG.
  - Callbacks sind unsigniert → Secret im Pfad + (GTop100) Key + optionale IP-Liste + Cooldown unter Kontosperre.

## 6. Was MidgardCP übernimmt / besser macht

Übernehmen: Rankings- und Log-Viewer-Umfang von FluxCP; Server-seitige Ausgabe statt Direktschreiben (bei uns: RODEX +
Gutschein-Items statt NPC-Polling); Addon-Gedanke
über Feature-Module; zrenderer als Sidecar und Referenz; go-racps Security-Pipeline und Postgres-Trennung; AetherCPs
Escrow/Attendance-Idee.

Besser: echte CSRF-Tokens; nur parametrisierte Queries; Besitz aus der Session; Ledger + Beleg-Tabelle + stabile Zustell-ID; RODEX als
online-sichere Zustellung mit Rückruf vor Ablauf; YAML direkt statt `yaml2sql`; Schema-Erkennung statt fester Version; keine HTTP-Cron-
Passwörter; Setup-Token statt Installer-Passwort; öffentliche API mit Scopes; Theme-Tokens statt PHP-Templates;
moderne Zahlungen mit Signaturprüfung; Tests gegen echtes rAthena.
