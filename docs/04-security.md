# 04 – Sicherheit

## 1. Bedrohungsmodell (Kurzfassung)

| Angreifer | Ziel | Wichtigste Gegenmaßnahmen |
|---|---|---|
| Anonymer Besucher | Kontoübernahme, Spam-Registrierung, SQLi, XSS | Rate-Limits, Captcha (optional, Turnstile/hCaptcha), parametrisierte Queries, Escaping/Sanitizing, CSP |
| Spieler | Dupe, fremde Daten (IDOR), Guthaben manipulieren | Besitzprüfung zentral, `account_id` nur aus Session, Ledger, Outbox, Idempotenz |
| Spieler mit Spiel-Strings | Stored XSS über Char-/Gilden-/Shop-Namen | React escaped; HTML nur aus serverseitig sanitisiertem Markdown; Namen nie als HTML |
| Kompromittierter GM/Admin-Account | Massenschaden | RBAC, 2FA-Pflicht für Admin-Rollen, Audit-Log, Re-Auth für kritische Aktionen, Limits für Gutschriften |
| Fremde Webseite | CSRF | SameSite=Lax + CSRF-Token (Session-gebunden) + Origin-Prüfung |
| Externe Dienste (Vote, Zahlung) | Gefälschte Callbacks | Signaturen (Stripe, PayPal, BTCPay, NOWPayments), Secret + IP-Allowlist bei Vote-Seiten, Event-ID unique. **Vote umgesetzt:** 128-bit-Secret im Pfad (konstante Zeit verglichen, rotierbar, nicht im Audit-Log), GTop100-`pingbackkey`, optionale IP-Liste (`X-Forwarded-For` nur von `trusted_proxies`), Hook außerhalb von `/api/v1` ohne Session/CSRF, Body ≤ 64 KiB, Cooldown unter Kontosperre; Vote-Link trägt ein Kürzel statt Name/E-Mail |
| API-Client mit Key | Missbrauch | Scopes, Rate-Tiers, Ablauf, Widerruf, Hash-Speicherung |
| Netzwerk | Mitlesen | TLS am Proxy (Easypanel/Traefik), HSTS, `__Host-`-Cookies; API-Antworten `Cache-Control: no-store`, außer der Handler wählt selbst (Bilder: öffentlich bzw. `private` mit kurzer Laufzeit, Ticket-Anhänge `private`) |

Vorbild für das, was **nicht** passieren darf: FluxCP CVE-2025-62797 (CSRF auf Passwort/E-Mail/Transfer, nur mit
SameSite „behoben“), GHSA-xvqv-25vf-88g4 (Stored XSS über Shop-Namen), Issue #416 (SQLi, IDOR, Ticket-Spoofing über
`$_POST['account_id']`, unbegrenzte Credits durch Low-GM) – Quellen in [12-landscape.md](12-landscape.md).

## 2. Authentifizierung

- **Web-Passwort:** Argon2id (m = 19 MiB, t = 2, p = 1 als Untergrenze, OWASP), Prüfung gegen Liste geleakter
  Passwörter optional (k-Anonymity HIBP, abschaltbar, standardmäßig **aus** wegen Datenschutz).
- **Sessions:** 256-Bit-Zufallstoken, Cookie `__Host-midgard_session` (`Secure`, `HttpOnly`, `SameSite=Lax`, `Path=/`;
  ohne https `midgard_session`), in der DB nur BLAKE2b-Hash; **neue Session** bei Login, zweitem Faktor (die
  Vor-Session wird gelöscht), Passwortänderung, 2FA an/aus; Idle-Timeout 7 Tage, absolut 30 Tage (konfigurierbar);
  „Alle Sitzungen abmelden“. Abmelde-Cookie mit denselben Attributen (sonst ignoriert der Browser `__Host-`).
- **2FA:** TOTP (RFC 6238, jeder Zeitschritt nur einmal), 10 Recovery-Codes mit 80 Bit Zufall
  (`xxxx-xxxx-xxxx-xxxx`, ohne 0/1/l/o), gespeichert als BLAKE2b über Server-Schlüssel, Konto-ID und Code (bei 80 Bit
  ist ein langsamer Hash unnötig; ohne Server-Schlüssel nützt ein DB-Dump nichts). 2FA einschalten beendet alle
  bisherigen Sitzungen. Pflicht für Rollen mit `admin.*`. **Rateschutz (Release-Review 0.1.0):** höchstens 20
  falsche Codes (TOTP oder Recovery) je Konto in 24 h, gezählt in Postgres (`mfa_attempt`, übersteht Neustarts und
  gilt über alle Instanzen); jeder Versuch wird **vor** der Prüfung gezählt, ein richtiger Code nimmt seinen Eintrag
  zurück. Darüber `429`, auch für den richtigen Code. Dazu das IP-Limit der Anmeldung auf `/auth/totp` und
  `/auth/reauth`. Ohne das Kontolimit kam ein Angreifer mit dem Passwort über viele IPs durch die 10⁶ Codes; jetzt
  bleibt es bei höchstens 3 × 20 / 10⁶ je Tag (Gegenprobe: Limit aus → Test rot).
- **Konten mit unbestätigter Adresse (Release-Review 0.1.0):** 2FA, Passkeys und Anbieter-Verknüpfungen erst nach
  der Bestätigung (`403 email_not_verified`, bei OAuth `?oauth_error=email_not_verified` beim Start und beim
  Abschluss). Übernimmt der echte Besitzer der Adresse ein solches Konto per Passwort-Reset, löscht der Reset vorher
  alle Passkeys, Verknüpfungen und 2FA (und beendet wie immer alle Sitzungen). Sonst hätte jemand ein Konto mit
  fremder Adresse anlegen, sich einen Passkey oder Discord eintragen und nach dem Reset weiter hineinkommen können
  (Pre-Account-Takeover). Bestätigte Konten behalten ihre Anmeldewege beim Reset. Gegenproben: Löschen bzw. Prüfung
  aus → Test rot.
- **Passkeys (M8, `src/webauthn.rs`, `api/passkeys.rs`):** WebAuthn mit auffindbaren Schlüsseln
  (`residentKey: required`) und **Pflicht zur Nutzerprüfung** (`userVerification: required`, Flag UV wird geprüft):
  Gerätebesitz plus PIN/Biometrie, deshalb ersetzt eine Anmeldung mit Passkey Passwort **und** zweiten Faktor (Sitzung
  mit `mfa_passed`). Eigene, schmale Relying-Party-Prüfung statt `webauthn-rs` (MPL-2.0, nicht in unserer
  Lizenzliste): `clientDataJSON` (Typ, Challenge, exakter Origin aus `server.public_url`, kein `crossOrigin`/
  `topOrigin`), `authenticatorData` (RP-ID-Hash = SHA-256 des Hosts, UP+UV, BS nur mit BE, keine Reste), COSE-Schlüssel
  ES256/P-256, EdDSA/Ed25519, RS256 ≥ 2048 Bit, Signatur über `authData ‖ SHA-256(clientDataJSON)` mit `ring`.
  CBOR-Leser nur für definite Längen, Tiefe ≤ 8, ≤ 64 Einträge, alle Längen geprüft. Attestation `none` (Passkeys werden
  zwischen Geräten synchronisiert; Herstellerprüfung bringt dort nichts). Challenges: 32 Zufallsbytes, serverseitig in
  `webauthn_challenge`, 5 min, einmal (beim Einlösen gelöscht), gebunden an Zweck und – bei Hinzufügen/Bestätigen – an
  das Konto. Signaturzähler: muss wachsen, außer beide sind 0 (synchronisierte Passkeys zählen nicht); Rücksprung →
  Ablehnung und Warnung im Log (möglicherweise kopiert); geprüft im selben `UPDATE`. `userHandle` muss zum Konto des
  Schlüssels passen. Hinzufügen und Entfernen brauchen eine frische Bestätigung; bestätigen geht auch mit einem Passkey
  (`/auth/reauth/passkey`). Nur mit https und Domain (oder `http://localhost`): Browser lehnen IP-Adressen als RP-ID ab.
  Staff braucht weiterhin TOTP (die Pflicht hängt am Konto, nicht an der Sitzung); Kontolöschung entfernt die Passkeys.
- **Anmelden mit Discord, Google, Apple, Steam (M6, je Anbieter abschaltbar durch Weglassen von `[oauth.<name>]`):**
  `/oauth/<name>/start` → Anbieter → `/oauth/<name>/callback`. Zustand (`state`, PKCE-Verifier, `nonce`, Zweck,
  Rücksprungpfad) liegt in einem mit dem Server-Schlüssel versiegelten Cookie (`/oauth`, 10 min), gebunden an diesen
  Browser; `state` wird in konstanter Zeit verglichen. Discord und Google: Authorization Code + PKCE (S256); Google und
  Apple zusätzlich `nonce` und Prüfung von `iss`, `aud`, `exp`, `nonce` im ID-Token (das Token kommt direkt vom
  Token-Endpunkt über TLS, daher ohne Signaturprüfung, OIDC Core 3.1.3.7). Apple: `response_mode=form_post`
  (Cookie dann `SameSite=None`, nur über https), Client-Secret als ES256-JWT aus dem `.p8`-Schlüssel. Steam: OpenID 2.0
  mit `check_authentication` beim Steam-Server, `return_to` und `op_endpoint` exakt geprüft, nur 17-stellige SteamIDs.
  Discord optional mit Pflicht-Mitgliedschaft in einem Discord-Server (`guild_id`, Scope `guilds.members.read`).
  Rücksprungpfade nur auf dieser Seite (kein `//host`, kein Backslash, keine Leer- oder Steuerzeichen – Browser
  entfernen Tabs aus URLs, `/%09/evil` würde zu `//evil`). Fehler kommen als `?oauth_error=<code>&provider=`
  zurück, nie mit Anbieter-Details.
- **Konto-Zuordnung:** Identitäten werden **nur** über (Anbieter, Subjekt) gefunden, nie über die E-Mail. Eine neue
  Identität, deren bestätigte Adresse schon ein Konto hat, wird **nicht** automatisch verknüpft
  (`account_exists`: erst dort anmelden, dann unter Sicherheit verknüpfen), es sei denn `[oauth] link_verified_email = true`:
  dann meldet eine vom Anbieter bestätigte Adresse am Konto mit **derselben bestätigten** Adresse an und verknüpft die Identität
  (nie bei unbestätigter Konto-Adresse, gesperrtem Konto oder wenn das Konto schon eine Identität dieses Anbieters hat;
  2FA bleibt Pflicht). Neue bestätigte Adresse → Konto ohne
  Passwort, angemeldet. **Ohne bestätigte Adresse** (Steam, unbestätigte Discord-Adresse) wird die Adresse abgefragt
  und das Konto erst angelegt, wenn Link oder Code aus der Mail benutzt werden. Die Identität wird dabei **nur** verknüpft,
  wenn das im Browser geschieht, der die Registrierung begonnen hat (Cookie `midgard_signup_bind`, in der Datenbank nur
  sein Hash, Migration 0019); sonst entsteht das Konto ohne sie. Die Mail beweist nur, dass jemand das Postfach liest,
  nicht, wer die Steam-ID mitgebracht hat: Ohne die Bindung könnte ein Angreifer die Adresse des Opfers eintragen und
  nach dessen Klick mit seiner Steam-ID in dessen Konto (Pre-Account-Hijacking, Sicherheitsreview 2026-11-26). Die
  Antwort ist immer `202` (keine Konto-Erkennung). Hat das Konto 2FA, folgt nach dem Anbieter `/auth/totp`.
- **Verknüpfen und Bestätigen über Anbieter** nur mit einer Session, die den zweiten Faktor bestanden hat; eine Session,
  die noch auf TOTP wartet, gilt auch nicht als frisch bestätigt (`reauth_at` erst nach dem zweiten Faktor). Sonst
  reichte das Passwort allein, um einem 2FA-Konto einen weiteren Anmeldeweg anzuhängen (Sicherheitsreview 2026-11-26).
- **Anmeldewege lösen:** nur mit frischer Re-Auth; der letzte Weg hinein bleibt (`last_sign_in`): kein Passwort, keine
  andere Identität und keine Anmeldung per Mail (abgeschaltet oder Adresse unbestätigt).
- **Re-Auth** (mit einem **bereits vorhandenen** Faktor, max. 10 min alt: Passwort, TOTP, ein Code per Mail
  `POST /auth/reauth/mail` an die bestätigte Adresse, oder eine bereits verknüpfte Identität über
  `/oauth/<name>/start?purpose=reauth` – die Identität muss zum Konto gehören, sonst `identity_mismatch`) für:
  Passwort ändern oder **erstes Passwort setzen**, 2FA an/aus, **Anmeldewege verknüpfen/lösen** – der neu verknüpfte
  Anbieter zählt dabei nicht –, Datenexport, Konto löschen, API-Key erzeugen, Realm-DB-Zugang ändern, Gutschriften >
  Schwelle. Verknüpfen ohne frische Bestätigung führt zurück mit `reauth_required`; nach der Bestätigung über einen
  Anbieter geht es direkt weiter zum Verknüpfen.
- **Sitzungen widerrufen:** Passwort-Reset, Passwortänderung, 2FA-Reset durch Admin und Kontosperre erhöhen
  `account.auth_epoch`; jede Anfrage prüft, dass die Session-Epoche passt (alle anderen Sitzungen sofort ungültig, auch
  ein bereits gestohlenes Cookie). Test mit einem zweiten, vorher ausgestellten Cookie.
- **Login-Schutz (umgesetzt in M2):** nur **Fehlversuche** zählen – höchstens 5 je (Ziel, Client-Netz) und 50 je Ziel in
  3 Minuten (Ziel = E-Mail beim Login, Konto bei zweitem Faktor/Re-Auth/Passwortänderung). Ein richtiges Passwort zählt
  nie; wer fremde Konten mit falschen Passwörtern bewirft, sperrt nur sich selbst aus (Test: Angreifer bekommt 429, der
  Besitzer meldet sich von anderswo an). Client-Netz = IPv4-Adresse bzw. IPv6-/64. Zusätzlich 30 Anfragen/min je
  Client-Netz auf den Auth-Routen. Limiter-Schlüssel nur aus geprüften Eingaben, Aufräumen jede Minute (kein
  Speicherwachstum durch Zufallswerte). Benachrichtigung bei neuem Gerät (optional, später).
- **Keine Konto-Erkennung:** Registrierung antwortet immer `202 check_mail` (neue Adresse → Bestätigungslink, bekannte →
  Hinweis-Mail mit Link zum Zurücksetzen), Passwort-Reset immer `202`; Login-Fehler einheitlich `invalid_credentials`
  mit Dummy-Hash bei unbekannter Adresse. Mails je (Adresse, Client-Netz) und je Adresse begrenzt.
- **Anmeldung und Registrierung per E-Mail-Link (M3/M6, abschaltbar `security.login_by_email_code`):** jede Mail
  enthält einen Link (`/magic#<token>`, 256 Bit) **und** einen 6-stelligen Code als Rückfallweg (anderes Gerät);
  beide liegen in **einer** Zeile, wer eins benutzt, verbraucht beides; 15 min, einmal; ein neuer ersetzt den alten.
  Das Token steht im Fragment (erreicht keinen Server, kein Log, kein Referer), und die Seite meldet erst nach einem
  **Klick** an – Mail-Scanner, die Links öffnen, verbrauchen ihn nicht. Gespeichert werden nur BLAKE2b-Hashes über
  Server-Schlüssel (Code zusätzlich über Konto bzw. Adresse). Anmeldung nur für bestätigte Adressen; Registrierung legt
  das Konto erst beim Benutzen an (das bestätigt die Adresse), eine bekannte Adresse bekommt stattdessen einen
  Anmeldelink – Antwort immer `202`. Je Code 5 Versuche, je Konto 20 Fehlversuche in 24 h über alle Codes (in Postgres,
  übersteht Neustarts) → höchstens 20 / 1 000 000 Trefferchance pro Tag; dazu die Fehlversuchs-Sperren wie beim Login
  und die Mail-Limits. Link/Code ersetzen **nur das Passwort**: Konten mit 2FA brauchen danach `/auth/totp`.
- **Mail-Pflicht:** Ist `public_url` https und kein SMTP konfiguriert, startet der Dienst nicht – außer mit
  `mail.log_only = true` (Reset-Links stünden sonst unbemerkt nur im Log).
- **Spielkonten verknüpfen** nur mit bestätigter E-Mail-Adresse und gültigem Benutzernamen; Limit je Web-Konto und je
  Spielkonto-Name (gegen Passwort-Raten über das CP).

## 3. First-Boot-Setup

1. Start ohne Admin → 32-Byte-Token erzeugen, nur Hash in `setup_state`, Klartext **einmal** ins Log
   (`SETUP TOKEN: …  open https://<host>/setup`). Kein Token in Env oder Dateien.
2. `/setup` verlangt das Token, legt den ersten Admin an (2FA-Einrichtung im selben Ablauf, empfohlen), testet
   Postgres, optional ersten Realm (Verbindungstest + Probe).
3. Danach ist `/setup` dauerhaft 404. Neues Token nur über CLI im Container (`midgardcp setup-token`), solange kein Admin
   existiert.
4. Token läuft nach 24 h ab; danach Neustart oder CLI.

## 4. Autorisierung

- **Umgesetzt (M3):** Extraktor `Staff` (Konto mit Rolle, 2FA wenn `require_2fa_for_admins`), jede Route prüft ihr
  Recht (`staff.need("game.ban")`); Rechte werden je Anfrage aus Postgres gelesen (Rollenänderung wirkt sofort).
  Ein automatischer Test ruft jede `/admin`-Route der OpenAPI-Beschreibung als Spieler und als Staff ohne 2FA auf.
- Maschinen-Banns (OdinGuard) treffen alle Konten auf einer Maschine: Hat ein GM-Konto sie benutzt, darf nur ein
  Administrator bannen; gleich- oder höherrangige Web-Konten und das eigene sind wie bei Spielkonto-Banns geschützt.
- **Rechte:** `admin.dashboard`, `accounts.view`, `accounts.lock`, `roles.manage`, `game.ban`, `ip.ban`,
  `news.manage`, `pages.manage`, `site.manage`; `*` nur für die eingebaute Rolle `admin` (`site.manage` hat keine
  eingebaute Rolle außer `admin`). Eingebaut: `gm` (alles außer `roles.manage`), `support`
  (Übersicht, Konten ansehen). Eigene Rollen im Rollen-Editor; ohne `*` nur unter dem eigenen Rang und nur mit
  Rechten, die man selbst hat.
- Besitzprüfung im Service, nicht im Handler: z. B. `CharacterService::get(owner: AccountId, realm, char_id)`.
- Admin-Aktionen mit Zielkonto prüfen Rollen-Hierarchie (kein Moderator kann einen Admin sperren).
- Gutschriften (Credits, Items) durch Staff: Tageslimit pro Rolle, Vier-Augen-Prinzip optional ab Schwelle.
- **Shop (umgesetzt, M7):** Kauf unter Zeilensperre des Kontos (Limit-Zählung und Abbuchung sehen einander; Store-Test:
  10 gleichzeitige Klicks bei Guthaben für 3 → 3 Käufe, Limit 2 → 2, derselbe Schlüssel 10× → 1; ohne die Sperre
  schlägt er fehl), Guthaben nie unter 0 (Ledger), Abbuchung + Bestellung + Inbox in einer Transaktion. Preis und
  Items kommen nur aus der Datenbank, nie vom Browser. Die Regel „nur Kostüme“ wird beim Kauf noch einmal auf genau
  die gekauften Items geprüft (Gegenprobe im HTTP-Test). Erstattung nur, solange alle Items warten: die Rücknahme
  sperrt die Inbox-Zeilen, eine gleichzeitig startende Zustellung gewinnt entweder vorher oder findet sie
  zurückgezogen. Bestellungen im DSGVO-Export.
- **Spenden über Stripe (umgesetzt, M7):** Webhook nur mit gültiger `v1`-Signatur (HMAC-SHA256 über `t.body`, konstante
  Zeit, 5 min Toleranz, andere Schemata ignoriert); gebucht wird aber nie aus dem Webhook-Körper, sondern erst nach
  dem Abruf der Checkout Session bei Stripe (Secret Key), und nur wenn Session-ID, `client_reference_id`, Betrag und
  Währung zur Zahlung passen (Gegenprobe im HTTP-Test: ohne Betragsvergleich bzw. ohne Signaturprüfung rot). Stripe-IDs
  gehen nur nach Zeichenprüfung in eine URL. Gutschrift genau einmal unter Zeilensperre der Zahlung (Store-Test: 20
  gleichzeitige Wege → 1; Gegenprobe ohne Sperre rot). Kartendaten erreicht MidgardCP nie (gehostete Checkout-Seite).
  Höchstens 5 offene Zahlungen je Konto und Tag.
- **Spenden über PayPal (umgesetzt, M7):** Webhooks werden per Postback an `verify-webhook-signature` geprüft – mit dem
  unveränderten Rohkörper (Gegenprobe: neu serialisiert → Test rot) – statt selbst ein Zertifikat von der URL aus dem
  Header zu laden (kein SSRF). Gebucht wird erst nach Abruf der Order mit eigenem Token und nur, wenn Referenz,
  Betrag (ohne Fließkomma umgerechnet) und Währung passen (Gegenprobe ohne Betragsvergleich rot). Einzug und Order
  sind über `PayPal-Request-Id` idempotent; Access-Token wird gecacht. IDs nur nach Zeichenprüfung in URLs.
- **Spenden über BTCPay und NOWPayments (umgesetzt, M7):** BTCPay-Webhook nur mit gültiger `BTCPay-Sig`
  (`sha256=` + HMAC-SHA256 über den Rohkörper, konstante Zeit); NOWPayments-IPN nur mit gültiger `x-nowpayments-sig`
  (HMAC-SHA512 über den Körper mit sortierten Schlüsseln, Zahlen wie in JavaScript; exakte Float-Rundung beim Parsen,
  sonst bricht die Signatur bei Gebühren wie `0.09853637216235617` – vom Unit-Test gegen NOWPayments' Node-Beispiel
  gefunden). Gebucht wird bei beiden erst nach Abruf beim Anbieter (BTCPay: Rechnung über den Store-Pfad, `Settled`;
  NOWPayments: `GET /v1/payment/{id}`, `finished`) und nur, wenn Store/Bestellnummer, Betrag und Währung passen
  (Gegenproben ohne Betragsvergleich rot). Eine IPN, die „finished“ behauptet, während die API „waiting“ sagt, bucht
  nichts (HTTP-Test). Keine IP-Liste nötig. Erstattung (NOWPayments `refunded`) oder von Staff ungültig markierte
  BTCPay-Rechnung bucht die Credits zurück; eine zweite Zahlung unter derselben Rechnung kann nichts zurückbuchen.

- **Discord-Rollen für Spender (umgesetzt, M7):** Bot-Token nur aus Umgebung/Datei, nie im Audit-Log oder in
  Antworten; MidgardCP ruft nur Rollen geben/nehmen am konfigurierten Server auf, IDs nur nach Ziffernprüfung in
  URLs. Der Bot kann nur Rollen unter seiner eigenen vergeben (Discord-Regel) – Staff sieht und wählt nur solche.
  Erstattungen und offene Chargebacks zählen nicht zur Summe (Gegenprobe im HTTP-Test). Gelöschte Konten oder gelöstes
  Discord verlieren die Rolle beim nächsten Abgleich.

## 5. Eingaben und Ausgaben

- Alle SQL-Queries parametrisiert (`sqlx::query!`/`QueryBuilder` mit Bind); kein String-Zusammenbau mit Eingaben.
  Ausnahme: Tabellennamen aus der Realm-Config (Whitelist `[A-Za-z0-9_]`, geprüft beim Laden).
- Validierung mit Typen (`serde` + `validator`/eigene Newtypes: `GameUserId`, `Email`, `CharName`).
- Markdown → HTML nur serverseitig (`pulldown-cmark`, umgesetzt für News): rohes HTML wird als Text ausgegeben,
  Link-/Bild-URLs nur http(s), mailto, relativ; Links `rel="noopener noreferrer nofollow"`. Kein `ammonia` (zieht
  das MPL-2.0-Crate `cssparser`; ohne HTML-Durchreichung unnötig).
- CSP (umgesetzt, jede Antwort): `default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src
  'self' data: blob:; connect-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'self'`,
  dazu `nosniff`, `Referrer-Policy: strict-origin-when-cross-origin`, `X-Frame-Options: SAMEORIGIN`,
  `Permissions-Policy`. Kein Inline-Script (das Theme-Skript vor dem ersten Rendern ist `/theme-init.js`).
  `style-src 'unsafe-inline'` bleibt, weil Radix Style-Attribute setzt. Mit `[assets.s3]` kommt der Origin von
  `public_url` zu `img-src` (beim Laden als reiner Origin geprüft; bei https-Seite nur https).
  Besucherstatistik (`public.umami_script`, Standard aus) läuft nur über einen Pfad der eigenen Seite, die Policy bleibt gleich;
  Query und Fragment (Tokens) werden nicht mitgezählt.
- **Umgesetzt (Launcher-Seite, M8):** `/launcher` hat eine eigene, engere Policy: `default-src 'none'`, kein Script,
  Styles und Bilder nur von hier, `frame-ancestors 'self' tauri://localhost http://tauri.localhost
  https://tauri.localhost` plus `public.launcher_frame_ancestors` (nur einfache Origins übernommen, Unit-Test gegen
  `;`-Einschleusung); ohne `X-Frame-Options`, das sonst überall `SAMEORIGIN` bleibt. Keine Cookies, keine Anmeldung,
  Titel escaped (Gegenproben: Titel roh bzw. `X-Frame-Options` dabei → Test rot). In echtem Chromium geprüft: im
  Sandbox-Frame des Patchers (Origin `null`) sichtbar, von einer nicht erlaubten Seite blockiert.
- **Umgesetzt (Widgets und CORS, Release 0.1.0):** `/embed/*` (Modul `widgets`, aus per Standard) hat dieselbe enge
  Policy wie `/launcher`, aber `frame-ancestors *` – oder `'self'` plus `public.embed_origins`, wenn die Liste gesetzt
  ist (nur `scheme://host[:port]`, beim Laden geprüft). Kein Script, keine Cookies, keine Formulare; Links öffnen in
  einem neuen Tab. **CORS** nur für `GET`/`HEAD` auf die öffentlichen, ohnehin anonymen Pfade (`/site`, `/status`,
  `/realms`, `/news`, `/pages`, `/downloads`, `/seasons`, `/classes`, `/assets`, `/shop`, `/donations`) und nur bei
  eingeschaltetem Modul: `Access-Control-Allow-Origin: *`, oder bei gesetzter Liste der passende Origin selbst mit
  `Vary: Origin`. Nie `Allow-Credentials`, nie für `/me`, `/admin`, `/auth` (Gegenprobe: Pfadfilter aus → Test rot).
  Im Browser von einer fremden Origin geprüft.
- **Umgesetzt (Banner):** Request-Body höchstens 64 KiB, nur `/api/v1/admin/site/hero` bis 8 MiB (auch ohne
  `Content-Length` abgeschnitten); das Bild wird mit Größengrenzen dekodiert und neu kodiert, nie roh ausgeliefert.
- Uploads (Ticket-Anhänge, Asset-ZIP, Crash-Dumps): Größenlimit, Typprüfung per Magic Bytes, ZIP-Bomb-Schutz (Summe
  entpackt, Anzahl Einträge, Pfad-Traversal), Auslieferung mit `Content-Disposition: attachment` außer Bilder.
- **Ticket-Bilder (umgesetzt, M6):** ≤ 5 MB Rumpf (vor dem Lesen begrenzt), Format per Magic Bytes (PNG, JPEG, GIF,
  WebP), Abmessungen vor dem Dekodieren geprüft (≤ 4096 px je Seite, ≤ 4096 × 2304 Pixel, Dekoder-Speichergrenze),
  Dekodieren außerhalb der Async-Worker; gespeichert wird nur das **neu kodierte** WebP – Metadaten (EXIF/GPS) und
  angehängte Daten (Polyglot-Dateien) überleben das nicht. Auslieferung als `image/webp` mit `nosniff` und der CSP der
  Seite; nur an den Hochladenden (Entwurf), den Ticket-Spieler (nicht bei Notizen) und `tickets.manage` (mit 2FA, wenn
  für Staff Pflicht) – alle anderen bekommen 404. Höchstens 10 ungesendete Bilder je Konto, nach 24 h gelöscht.

## 6. Geheimnisse

- `MIDGARD_SECRET_KEY` (32 Byte, Base64) → HKDF-Ableitungen: Verschlüsselung von Realm-DB-Passwörtern, OAuth-Tokens,
  TOTP-Secrets, Webhook-URLs (XChaCha20-Poly1305), CSRF-HMAC. Rotation (zweiter Schlüssel `MIDGARD_SECRET_KEY_OLD`
  zum Entschlüsseln, Job verschlüsselt neu) ist **noch nicht umgesetzt**: Ein neuer Schlüssel macht die damit
  verschlüsselten Werte unlesbar (Realm-DB-Passwörter neu eintragen, 2FA neu einrichten, Sitzungen enden).
- **Log-Viewer:** Chat-Logs enthalten private Nachrichten; nur `logs.chat` (standardmäßig Admins) darf sie lesen, und
  jeder Abruf landet mit Filter im Audit-Log. Alle Log-Abfragen sind lesend, parametrisiert und nach 5 s abgebrochen
  (große Tabellen ohne Index auf `char_id`: `picklog`, `zenylog`, `cashlog`).
- API-Keys (umgesetzt, M8): `mcp_<8 Zeichen Präfix>_<43 Zeichen Base62>` (~256 Bit); gespeichert: Präfix + BLAKE2b-256,
  Vergleich in konstanter Zeit (Gegenprobe: nur Präfix geprüft → Test rot); unbekannt, widerrufen und abgelaufen
  antworten gleich (401 `api_key_invalid`, `WWW-Authenticate: Bearer … error="invalid_token"`). Anzeige einmal, Erzeugen
  nur mit frischer Re-Auth und `api_keys.manage`, Audit ohne Secret. Ein Key ist kein Konto und schickt keine
  Cookies: er öffnet nur, was seine Bereiche nennen; Rate-Limit je Key nach Stufe. `/mcp` prüft `Origin` (DNS
  Rebinding, MCP-Spezifikation) und schreibt nur mit `mcp:write`. **Nie mehr als der Ersteller (Release-Review
  0.1.0):** Erzeugen verlangt für jeden Bereich die passende Staff-Berechtigung (`mcp:read` → `accounts.view`,
  `mcp:write` → `game.ban`); bei jeder Anfrage muss der Ersteller noch aktiv sein und diese Berechtigungen haben,
  sonst `401 api_key_invalid` (entzogene Rolle oder gesperrtes Konto wirkt sofort). Bann/Entbannen per Key trifft
  weder Spielkonten des Erstellers noch solche von Web-Konten mit gleichem oder höherem Rang (außer der Ersteller hat
  `*`). Gegenproben: Berechtigung beim Erzeugen bzw. Rangprüfung aus → Test rot.
- Logs: Redaction für `password`, `token`, `secret`, `authorization`, `cookie`.

## 7. Datenschutz (DSGVO) [Vorschlag]

- **Umgesetzt:** Export der eigenen Daten (`GET /me/export`, JSON: Konto, Sitzungen mit IP, Rollen, Spielkonto-
  Verknüpfungen, Profile, Inbox, Ledger, Attendance, Votes, Tickets ohne Staff-Notizen, Audit-Einträge; **keine**
  Geheimnisse) und Kontolöschung (`POST /me/delete`, Staff auf Anfrage `POST /admin/accounts/{id}/delete` mit Recht
  `accounts.delete`). Beides nur mit frischer Bestätigung (Passwort/2FA, 10 min; eine Anmeldung zählt). Löschung in einer
  Transaktion: Sitzungen, 2FA, Tokens, Codes, Verknüpfungen, Profile, Vote-Kürzel, Tickets weg; wartende Inbox-Einträge
  `revoked`; Votes ohne IPs; Konto pseudonymisiert (`deleted+<id>@invalid`, „Deleted account“, ohne Passwort,
  `status = deleted`). Bleiben (pseudonymisiert): Ledger (Buchhaltung), Audit-Log (Sicherheit), Vote-Historie.
  Abgelehnt, solange Zustellungen unterwegs sind (`deliveries_open`) oder das Konto Staff-Rollen hat. Spielkonten in
  der Realm-DB bleiben unberührt (Hinweis im UI und in der Mail). Abschieds-Mail an die alte Adresse.
- Aufbewahrung: Sessions 30 Tage nach Ablauf, Audit 1 Jahr (konfigurierbar), IPs in Logs nach 30 Tagen kürzen.
- Seiten für Impressum/Datenschutz als Vorlage (Betreiber füllt aus); Hinweis, dass Spenden für Ingame-Vorteile
  rechtlich wie Verkauf digitaler Inhalte behandelt werden können (keine Rechtsberatung).
- Hinweis zur Rechtslage bei Gravity-Inhalten (Sprites): MidgardCP liefert keine Spieldaten aus, der Betreiber importiert
  sie selbst.

## 8. Lieferkette und Prüfung

- `cargo deny` (Lizenzen, Advisories), `cargo audit` in CI, `pnpm audit` + `osv-scanner` für das Frontend.
- Reproduzierbares Image, SBOM (`syft`), Signatur (`cosign`, keyless über GitHub OIDC) in M8.
- Sicherheitsreview vor v1.0 (Security-Agent + externe Augen), `SECURITY.md` mit Meldeweg.
- Fuzzing der Parser, die fremde Daten lesen (YAML-Overlay, ZIP-Import, Vote-Callbacks) mit `cargo fuzz`.
