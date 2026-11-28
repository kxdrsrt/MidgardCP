# 03 – Datenmodell (`midgard_cp`, PostgreSQL 17)

Migrationen: `crates/midgard-store/migrations/NNNN_name.sql` (`sqlx migrate`), nur vorwärts, jede mit Test.
Zeitstempel `timestamptz`, IDs `uuid` (v7, sortierbar) außer wo rAthena-IDs gespiegelt werden.
Geld immer als `bigint` in kleinster Einheit + `currency char(3)`.

## 1. Identität und Zugang

| Tabelle | Wichtige Spalten | Zweck |
|---|---|---|
| `account` | `id`, `email citext unique`, `email_verified_at`, `password_hash` (Argon2id, nullable bei Anmeldung nur per Mail-Link oder Anbieter), `display_name`, `locale`, `role_id`, `status` (active/locked/deleted), `auth_epoch int` (Sitzungs-Widerruf), `created_at` | Master-Konto |
| `account_totp` | `account_id`, `secret_enc`, `confirmed_at`, `recovery_codes_hash[]` | 2FA |
| `passkey` | `account_id`, `credential_id` (unique), `public_key` (COSE), `alg`, `sign_count`, `name`, `aaguid`, `backup_eligible`, `backed_up`, `created_at`, `last_used_at` | **umgesetzt (0027):** Passkeys |
| `webauthn_challenge` | `challenge` (32 Byte), `purpose` (`register`/`login`/`reauth`), `account_id`, `expires_at` | **umgesetzt (0027):** Einmal-Challenges, 5 min |
| `account_identity` | PK (`provider`, `subject`), `account_id` (je Anbieter höchstens eine), `email`, `display_name`, `created_at`, `last_used_at` | Anmelden mit Discord/Google/Apple/Steam (Migration 0017); keine Anbieter-Tokens gespeichert |
| `login_code` | `account_id`, `code_hash`, `link_hash`, `attempts`, `expires_at`, `used_at` | Anmeldelink + Code per Mail (eine Zeile, beides einmal) |
| `signup_link` | `email`, `display_name`, `locale`, `provider`/`subject` (nach Steam), `link_hash`, `code_hash`, `attempts`, `expires_at`, `used_at` | Registrierung per Mail; Konto entsteht erst beim Benutzen (Migration 0018) |
| `session` | `id`, `token_hash` (BLAKE2b-256), `account_id`, `auth_epoch`, `created_at`, `last_seen_at`, `expires_at`, `reauth_at`, `ip`, `user_agent`, `mfa_passed` | serverseitige Sessions |
| `email_token` | `token_hash`, `account_id`, `purpose` (verify/reset/change), `payload`, `expires_at`, `used_at` | Einmal-Links |
| `role` / `permission` / `role_permission` | Rollen mit feingranularen Rechten (`accounts.ban`, `cms.edit`, `shop.manage`, `logs.view`, `logs.chat` …) | RBAC statt nur „Level“ |
| `setup_state` | `token_hash`, `created_at`, `consumed_at` | First-Boot |

## 2. Realms und Spielkonten

| Tabelle | Spalten | Zweck |
|---|---|---|
| `realm` | `id text pk`, `name`, `config jsonb`, `secrets_enc bytea`, `enabled`, `sort` | Realms aus UI (Datei-Realms haben Vorrang) |
| `realm_status` | `realm_id`, `checked_at`, `login_up`, `char_up`, `map_up`, `online`, `peak_today` | Status-Job |
| `realm_capability` | `realm_id`, `caps jsonb`, `probed_at`, `problems jsonb` | Schema-Erkennung |
| `game_account_link` | `account_id`, `realm_id`, `game_account_id int`, `userid`, `linked_at`, `hwid_lock bool`; **unique (`realm_id`, `game_account_id`)** | Verknüpfung |
| `char_privacy` | `realm_id`, `char_id`, `show_equip`, `show_location`, `show_in_rankings`, `show_guild` | Privatsphäre je Char |
| `castle_owner` | `realm_id`, `castle_id`, `guild_id` (0 = niemand), `guild_name` (damaliger Name), `at`, `first_seen` | **umgesetzt (0012):** WoE-Verlauf; eine Zeile je beobachtetem Besitzwechsel, `first_seen` = Stand beim ersten Blick |

## 3. Escrow, Ledger, Zustellung

| Tabelle | Spalten | Zweck |
|---|---|---|
| `escrow_item` | `id`, `account_id`, `source` (attendance/vote/shop/admin/season/event), `source_ref`, `item jsonb` (**ein** Stapel: nameid, amount, refine, cards, options, bound), `state` (pending/delivering/in_game/received/recalled/needs_review/revoked/expired), `delivery_id uuid` (je Anspruch neu; eine alte ID ist erst nach Tombstone in der Realm-DB aufgegeben), `realm_id`, `char_id` (ab Anspruch unveränderlich), `lease_until`, `lease_token`, `mail_ids bigint[]`, `expires_at`, `created_at` | Web-Inbox; Zustandsübergänge nur über bedingte `UPDATE … WHERE state = …` |
| `delivery_attempt` | `id`, `escrow_item_id`, `delivery_id`, `attempt`, `result` (written/duplicate_receipt/failed/precondition), `error`, `started_at`, `finished_at` | Versuchs-Historie, Abgleich |
| `wallet` | `account_id`, `currency` (event_points, vote_points, credits), `balance bigint` (nur Cache, `CHECK >= 0`) | **umgesetzt (0014):** Kontostand; Zeile wird bei jeder Buchung gesperrt (`FOR UPDATE`) |
| `ledger_entry` | `id`, `account_id`, `currency`, `amount` (±, ≠ 0), `balance_after`, `reason`, `ref_type`, `ref_id`, `idem_key` (unique), `created_by`, `created_at`; **append-only** (Trigger verhindert UPDATE/DELETE) | **umgesetzt (0014):** Quelle der Wahrheit für Guthaben; gleicher `idem_key` = einmal gebucht |

`wallet.balance` = Summe der `ledger_entry`; Konsistenz-Check stündlich im Server (`ERROR`-Log je Abweichung). Gemessen:
40 parallele Abbuchungen von 10 bei Saldo 100 → genau 10 gebucht; 20 parallele Buchungen mit gleichem Schlüssel → 1.

## 4. Inhalte und Community

| Tabelle | Zweck |
|---|---|
| `news` (Markdown, `published_at`, `realm_id`, `pinned`, Autor) | News; Server rendert Markdown beim Speichern (`pulldown-cmark`, rohes HTML wird Text, nur sichere URL-Schemata) |
| `page` (Slug, Markdown, Sichtbarkeit) | statische Seiten (Regeln, Impressum, Datenschutz) |
| `download` (Titel, URL oder Asset, Größe, SHA-256, Mirrors) | Downloads (Client, Patcher) |
| `changelog_entry` | Changelog (auch für den Patcher) |
| `ticket` (Kategorie, Betreff, Realm, Zustand `open`/`answered`/`closed`, zugewiesen), `ticket_message` (`staff`, `internal`, Text ≤ 5000) | **umgesetzt (0016):** Support; `account_id` immer aus der Session (FluxCP #416); Spieler-Abfragen sind eigene Store-Funktionen mit `account_id`-Filter, Notizen nur in Staff-Abfragen. `ticket_attachment` (0021): Bild als WebP in `bytea`, Entwurf des Hochladenden (`message_id` leer, nach 24 h gelöscht), beim Senden in derselben Transaktion an die Nachricht gebunden; geht mit dem Ticket |
| `attendance_claim` (PK `account_id`, `day`; `streak`, `step`, `reward`, `escrow_id`/`ledger_id`) | **umgesetzt (0014):** tägliche Belohnung; der Kalender liegt als JSON in `site_setting` (`attendance`), Schalter in `site_setting` (`features`) |
| `vote_token` (Kürzel je Konto, 12 Zeichen A–Z/2–9), `vote_event` (jeder Callback mit Ergebnis `credited`/`cooldown`/`unknown_voter`/`failed`/`no_reward`, Quell- und Wähler-IP) | **umgesetzt (0015):** Vote-for-Points; Listen liegen als JSON in `site_setting` (`vote`, mit Secret je Liste); Cooldown-Prüfung unter Kontosperre; IPs nach 90 Tagen auf NULL |
| `season`, `season_baseline`, `season_result` | Saison: Realm, Wertung (`base`/`mvp`/`pvp`), Zeitraum, Belohnungen je Platzbereich (jsonb), Zustand `scheduled → running → finished` oder `cancelled`; Ausgangsstand (PvP) beim Start; eingefrorenes Ergebnis mit Spielkonto, Belohnung und `paid_at` (genau einmal, in derselben Transaktion wie die Zahlung) – Migration 0020 |

## 5. Shop und Zahlungen (Modul `shop`, `donations`)

| Tabelle | Zweck |
|---|---|
| `shop_product` (Name, Beschreibung, Kategorie als Text, Item-Stapel jsonb, Währung, Preis, Limit pro Konto, Zeitraum, aktiv, Reihenfolge) | **umgesetzt (0022):** Shop; Regel `cosmetic`/`any` in `site_setting` (`shop`) |
| `shop_order` (Konto, Produkt, `client_key` unique je Konto, Name/Items/Preis wie beim Kauf, Ledger-Buchung, Erstattung mit Gegenbuchung, Staff, Grund) | **umgesetzt (0022):** eine Bestellung = ein Produkt; Inbox-Einträge mit `source = shop`, `source_ref` = Bestellung |
| `payment` (Konto, Anbieter, Anbieter-ID unique – Stripe-Session, PayPal-Order, BTCPay-/NOWPayments-Rechnung –, Referenz für Erstattungen – PaymentIntent, Capture, Rechnung, NOWPayments-Zahlung –, Paket, Betrag in Cent, Währung, Credits, Zustand `created`/`paid`/`failed`/`expired`, Ledger-Buchung, erstatteter Betrag, Dispute-Status, zurückgebucht, Fehlbetrag) | **umgesetzt (0023):** Spenden; Gutschrift mit Schlüssel `donation:<id>` unter Zeilensperre; Rückbuchungen mit `donation-adj:<id>:<n>` |
| `discord_donor_role` (Konto, Discord-ID, gegebene Rolle oder `NULL` = nicht auf dem Server, Zeitpunkt) | **umgesetzt (0024):** was MidgardCP vergeben hat, damit nur Änderungen an Discord gehen; ohne Fremdschlüssel, damit die Rolle nach dem Löschen eines Kontos noch entfernt wird |
| `webhook_event` (Anbieter + Event-ID als Schlüssel, Art, Zahlung, Ergebnis, Eingang) | **umgesetzt (0023):** jede echte Zustellung einmal, für Staff nachvollziehbar (kein Rohkörper gespeichert) |

## 6. Betrieb

| Tabelle | Zweck |
|---|---|
| `setting` (Schlüssel, jsonb, geändert_von) | Admin-Einstellungen, inkl. Feature-Flags |
| `theme` (Name, Tokens jsonb, Logo/Banner-Asset, aktiv) | Theme-Engine |
| `api_key` (Präfix, `hash`, Name, Scopes, Rate-Tier, `last_used_at`, `expires_at`, `revoked_at`) | **umgesetzt (0025):** API-Keys (Format `mcp_<prefix>_<secret>`, nur BLAKE2b gespeichert; `last_used_at` höchstens einmal pro Minute geschrieben) |
| `fluxcp_import` (Realm, Art `news`/`page`, FluxCP-ID, Ziel) · `fluxcp_credit` (Realm, Spielkonto, Guthaben, `claimed_by`, `claimed_at`) | **umgesetzt (0026):** was aus FluxCP übernommen wurde, und vorgemerkte Credits bis zum Verknüpfen des Spielkontos |
| `audit_log` (Zeit, Akteur, Aktion, Ziel, Realm, IP, Details jsonb) **append-only** | Audit |
| `job_run` (Job, Start, Ende, Ergebnis, Fehler) | Scheduler-Historie |
| `asset` (Schlüssel, Art, Größe, Hash, Quelle, Realm) | Asset-Katalog |
| `notification_target` (Discord-Webhook-URL verschlüsselt, Ereignisse) | Benachrichtigungen |
| `odinguard_crash` (Konto, Zeit, Build, Datei-Asset, Hash) | Crash-Uploads (wenn OdinGuard das unterstützt) |
