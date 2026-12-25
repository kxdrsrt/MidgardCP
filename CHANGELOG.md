# Changelog

All notable changes to MidgardCP are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
and the project uses [Semantic Versioning](https://semver.org/). Before 1.0, a minor version (0.x) may contain breaking
changes; they are always listed under **Breaking**.

## [Unreleased]

### Added

- `[public] umami_script` and `umami_website_id` (default off): visitor statistics with a self-hosted Umami. Only a script path of this site, so the content security policy stays as it is; query and fragment (sign-in and payment tokens) are never counted, Do Not Track is respected
- Sign-up through a provider offers the provider's profile picture (Discord avatar, Google `picture`, Steam `avatarfull` when a Steam API key is set): `GET /auth/oauth/pending` returns it as `picture` (a `data:` URL, fetched and processed by the server like an upload); the form shows it pre-filled, it can be changed or removed. The page also tells people with an account to sign in and link the provider under Security instead of making a second account.
- `[oauth] link_verified_email` (default off): a provider sign-in whose address the provider confirmed signs in to the web account with the same confirmed address and links the identity to it, instead of asking to sign in there first (`account_exists`). Not for an account with an unconfirmed address, a locked one, or one that has an identity of that provider already; 2FA still applies.
- Passwords may be short: the master account needs 4 characters (was 10), a game account password 4–23 printable ASCII characters (was 6–23). No composition rules. The login server checks its own minimum (`password_min_length`) only for accounts made in the game, not for those the control panel makes.
- Realm option `online_hides_gm` (default `true`): `false` counts and lists administrators in "who is online" and the player count too, for a server before launch (testers are administrators) or one where the staff play like everybody. Rankings and the ban protection keep using `gm_group_min`.
- `scripts/animate-banner.py`: an animated WebP banner (or logo) from a transparent logo; the server serves a hand-placed `hero-<n>.webp`. Nav icons before the main menu entries. Documentation of the look options in `docs/09-deployment.md` §4c.
- Sign in by magic link with the user name as well as the e-mail address (`/auth/login-code/request` and `/auth/login-code` accept either; the answer is the same for a name nobody has). On the sign-in page "Sign in with magic link" sends the mail at once when something is typed in; "Use another e-mail or user name" leads back.
- `/sso/signup?client=<id>` and `start_url` in `[[sso.client]]`: the "Sign Up" button of a site opens the registration here and, once the person is registered and signed in, leads back to the site's own sign-in. After a sign-in the web app now loads `/me` as a full page, so a waiting sign-in of another site is continued.
- Mail footer with icon links (`discord`, `github`, `forum`, `panel` or an image URL per link in `[[mail.brand.links]]`), the Gravity trademark notice and a credit line; the code is set in heavy typewriter type. "Made by Chuu" in the footer of the web app, the launcher page and the mails.
- Link previews: the page head carries the site name, tagline and Open Graph / Twitter tags with a picture (`server.preview_image_url`, else the banner, else the logo), so shared links look right in Discord, Telegram and social sites. In mails the account name is bold and the code sits in a box.
- Master account: sign-up asks for a user name and a password (also after Discord/Google/Apple/Steam); the same name becomes the login name and the name of a game account in every realm (`signup_game_account` per realm), made once the e-mail address is confirmed (sealed password in `account.signup_secret`, optional separate game name and game password). Sign-in works with the e-mail address or the user name. A provider with a confirmed address finishes at once; Steam still confirms by mail.
- The master account name may hold letters (also accented Latin ones), digits, single spaces and `. _ -` (3–30 characters); the game needs `A-Z a-z 0-9 _` (4–23) as name and printable ASCII without spaces as password, so a name or password that does not fit asks for a separate game name (`game_username`) or game password. The sign-up form lists the allowed characters; the gender question is gone (characters pick their gender in the game).
- A user name that exists as a game account already (made by hand, before master accounts) can be taken over at sign-up with that game account's password: the game account is linked, not made, and keeps its password and rights.
- The home page's download button moves a little (the arrow dips, a sheen crosses now and then; off with reduced motion).
- Profile picture for the master account (`PUT/DELETE /me/avatar`, also `avatar` in the sign-up forms): cut square and scaled to 256 px in the browser and again on the server, shown in the header and on the account page. Sites that sign in with MidgardCP get it as `picture` in `/sso/userinfo` and from `/sso/avatar/{sub}`.
- The signed-in area has a navigation on the left (player pages, and the administration for staff) with icons; on small screens it is a row that scrolls sideways.
- Server Info page (`/info`): rates side by side, what both servers have in a wide card (two columns), then the first realm on the left and the second on the right; the texts are pages written in Staff → Pages (`info-common`, `info-<realm id>`, each with an optional German `-de` version), the rates come live from the realm configuration. The status cards on the home page link to the list of players; the player count sits under the realm name in the header; the header no longer breaks into two rows.
- Header: the realm chips come first, the menu shows only icons below 1500 px (so it never has to scroll), sign-in and registration are one button. The home page's download button is not repeated in the header.
- Every page has its own link preview (title and text for Discord, Telegram, …): "<server> – Server Info" and so on for the info, players, rankings, market, database, download, news, seasons, shop, donate, sign-in and registration pages, and the title of a static page for `/p/<slug>`. Staff → Website has a card "Link previews" to change the texts per page.
- Sign-up form: the optional profile picture comes first, e-mail, user name and password are marked with a star, the password hint lists what is allowed (anything; at least 4 characters).
- Game groups: staff with the new permission `game.groups` (the administrator has it) set the group (`login.group_id`) of a game account on the account page and on the new page Staff → Game accounts, which also finds game accounts nobody linked yet; a reason is required and goes to the history. A realm can map web roles to groups (`role_groups = { admin = 99, gm = 40 }`, names for the picker in `groups = [{ id = 99, name = "Supreme Admin" }]`): when the roles of a master account change, its game accounts there follow (up, down, back to 0 when the last mapped role goes); groups no role stands for stay as they are, and a game account that is linked or made later is raised to what its roles say. Groups from `gm_group_min` up need an administrator.
- Confirming the e-mail address (`/auth/verify-email`) and opening a sign-in or sign-up link (`/magic`) now sign the person in at once (the magic page no longer waits for a click; the button only shows if it failed). `GET /sso/go` starts the sign-in of the first SSO client with a `start_url`; the footer's forum link uses it for signed-in people, so the forum needs no second login.
- Three game accounts per master account and realm (`security.max_game_accounts_per_realm`, default 3; the first is made at sign-up, two more in the control panel). Every master account has a number and owns a block of three consecutive game account ids that is the same in every realm (`security.game_account_id_base` + 3 × (number − 1) + slot, 2000000 by default), so the accounts of one person sit together in the game database. If a reserved id was taken by a row made by hand, the account gets an ordinary id. Staff see the number and the three ids on the account page and can search for a game account id or `#<number>`.
- Throw-away mail services are refused at sign-up (`security.block_disposable_email`, built-in list from disposable-email-domains (CC0), `email_domain_block`, `email_domain_allow`).
- Login: "Sign in with magic link" sends the mail at once when an address is typed in.
- HTML mails: every mail is now multipart (complete plain text plus a responsive HTML part with a header, a button for the link, the code in large type and a footer). Look set under `[mail.brand]` (`name`, `logo_url`, `logo_width`, `header_color`, `accent_color`, `accent_text_color`, `links`). The subject of sign-in, sign-up and confirmation mails no longer contains the code.
- Sign-in for other sites (forum): MidgardCP as an OAuth 2.0 provider (`[[sso.client]]`, `/sso/authorize`, `/sso/token`, `/sso/userinfo`; authorization code flow with PKCE, sealed one-time codes, `/login` continues through `/me`). See docs/09 §4a.
- README banner and logo in a Ragnarok-style serif (Cinzel Decorative, OFL), under `docs/assets/`.
- `Strict-Transport-Security: max-age=31536000` (without `includeSubDomains`) on every answer when `server.public_url` is https.
- `GET /sso/profile/{who}` answers `410` with `{"status":"deleted"}` for a deleted account (`404` stays for a locked or unknown one), so a site that keeps a copy of the person (the forum) can end its logins and remove the personal data.
- The page carries the `/site` answer (`<script id="site-data" type="application/json">`), so the first paint already has the server's name, links and modules: no flash of the default name, no late footer links.

- `security.unverified_account_days` (default 7, `0` = never): a sign-up whose e-mail address nobody confirmed is deleted after that many days, so a user name or an address cannot be held for ever (hourly job, audit entry `account.purged_unverified`). Accounts with a linked sign-in, a game account, a role or a booking are never touched.

- A game account name that a sign-up still waiting for its confirmation holds is refused for another sign-up (`game_username_taken`/`username_taken`), so the second person no longer ends up silently without a game account.

- Downloads page: when a platform has an installer, it is the one big tile and says that the full or the small client is chosen at the first start; offline packages and the like are a slim "Alternative" row below it instead of a second tile.

### Changed

- Dev environment: the default folders of the game trees next to this repository are now `../ro-xAthena-HR`, `../ro-xAthena-M-LR` and `../ro-OdinGuard` (were `../xAthena-HR`, `../xAthena-M-LR`, `../OdinGuard`) in `docker/docker-compose.dev.yml`, `config/midgard.dev.toml` and the scripts. Rename your folders or set `RATHENA_HR`, `RATHENA_MLR`, `RATHENA_DIR` and `ODINGUARD`.

### Breaking

- The sign-in `handle` for other sites (`/sso/userinfo`, `/sso/profile/{who}`, `/sso/avatar/{who}`) is now `bro-` plus the last 12 hex digits of the account id (the random part of the UUIDv7) instead of the first 12 (the creation time in milliseconds, guessable and shared by accounts made in the same millisecond). A site that stored the old handle as the person's id must rewrite it (the forum's `login_providers.identifier` and `users.username`).

### Fixed

- Narrow screens: pages with a long unbreakable word or a wide row (downloads, Staff → Client assets, Donate, Modules) no longer scroll sideways; a one-column grid now has a minimum track width of 0.
- The footer no longer grows by a row when the server status arrives (the row keeps its height while loading).
- A query that the server refused (module off, not found, not signed in) is not retried and shows its message at once.
- Staff search by game account id finds the web account that the id is linked to before the one whose block it lies in (an ordinary id taken after a collision no longer points at a stranger).
- The browser tab and history named every page like the server (the app overwrote the server's page title); now "<page heading> – <server>", also after navigating inside the app.
- A "Skip to content" link is the first thing a keyboard reaches (WCAG 2.4.1).
- A confirmed sign-up whose realm database could not be reached (a game server deploy) is no longer left without a game account: the sealed data is kept and the account is made on a later pass (every 5 minutes, up to 3 days). A pass never makes a second account in a realm that has one. Sign-up no longer fails with `realm_unavailable` while a realm database is down: the name is checked where the realm is reachable, the realm's game account follows later.
- The 2FA step of the sign-in has a way out ("Use another account or method") that ends the half-open session. The 2FA QR code is made also when `server.public_url` has a port or a path (the issuer is the host). Unknown pages get a title and heading; the launcher preview in Staff → Modules loads the shipped font. The downloads page shows one slim "coming soon" row for a platform without downloads, and no platform rows at all when no download is recognised as one. English mails start their sentences with a capital letter. The sign-up form no longer claims that a name or password of 3 characters (or a 2-character name) has game-incompatible characters: it says nothing about the game until the value is long enough, then the server names the real problem; the texts say "does not fit the game" (also for too long values).
- Ten error codes had no translation (`no_mfa_pending`, `totp_not_started`, `reason_invalid`, …) and showed the generic error.
- The game accounts page says what to do when no game account was made at confirmation (the name was taken meanwhile).
- docs/09: a paragraph was torn into the middle of another one.

### Security

- Dependencies: `serde_json` 1.0.157 (RUSTSEC-2026-0649, -0650, -0659) and `lettre` 0.11.26 (RUSTSEC-2026-0665 to -0669).

## [0.1.0] - 2026-11-28

First public release.

### Added

- **Dashboard instead of a plain start page:** the latest news of all realms as a carousel (swipe, arrows, dots, keyboard; moves
  on by itself but not while the pointer or focus is inside or with "reduce motion"), the status of every realm next to each
  other, quick links for signed-in players, and the community links with their network icons (Discord, YouTube, Facebook,
  Instagram, TikTok, X, Twitch, GitHub, forum).
- **Realm status in the header:** one small chip per realm with three dots (login, char, map server) and the players online;
  the chips also switch the realm, replacing the realm drop-down.
- **Download button** in the header and as the main button of the dashboard.
- **Rankings and WoE in one place** (a WoE tab; `/castles` redirects). The German texts keep game terms (WoE, Map).
- **Setup asks for the first password twice.**
- **Header stays on one line for signed-in players and staff:** Staff, Characters, Game accounts, Inbox and the optional
  Tickets, Vote and Attendance entries moved into the account menu.
- Preferred realm per account (`PUT /me/preferences`, `preferred_realm` in the session; set under My account): the realm the
  pages show first when no realm was picked in this browser.
- **Core:** single binary (Axum, SQLx, Tokio) serving the API and the embedded React app; own PostgreSQL database,
  any number of rAthena realms (MariaDB/MySQL) with schema detection and separate read/write users; rAthena YAML
  (items, monsters, drops, imports) read directly with per-realm rates; one-time setup token; internal scheduler.
- **Accounts:** web accounts with e-mail/password (Argon2id), magic link and e-mail code, Discord (optional guild
  membership), Google, Apple and Steam sign-in, TOTP 2FA with recovery codes, passkeys (WebAuthn); several game
  accounts per realm; sessions, CSRF tokens, re-authentication, rate limits, audit log, data export and account deletion.
- **Player hub:** characters with equipment, guild and privacy toggles; self-service (reset position and look, swap
  slots); character pictures in 8 directions and 3 poses through an optional zrenderer sidecar; rankings, who is
  online, WoE castles, server status with history; item and monster database; vending and buying store search;
  public profiles.
- **Web inbox:** dupe-safe delivery by RODEX or a courier NPC with outbox, ledger and receipts (chaos-tested against
  the real rAthena schema).
- **Optional modules** (off by default): attendance, vote for points, seasons, support tickets with screenshots,
  item shop with a multi-item dressing room, donations (Stripe, PayPal, BTCPay, NOWPayments) with Discord donor roles,
  Discord webhooks, launcher page for game patchers, OdinGuard anti-cheat, widgets for other websites with CORS for
  the public API.
- **Staff:** accounts, game accounts, bans, IP bans, roles and permissions, rAthena log viewer, item sending, news,
  pages, downloads, theme editor, client asset import (client folder or ZIP), FluxCP import (news, pages, credits),
  API keys with scopes, MCP server for AI assistants.
- **Asset bucket** (optional): item, monster and map pictures mirrored to an S3-compatible bucket (Cloudflare R2, AWS
  S3, MinIO); browsers switch to it once it holds the current version completely.
- **Operations:** Dockerfile, Docker Compose and Easypanel files, multi-arch image on GHCR with SBOM, provenance and
  cosign signature, CI with the full test suite and a browser end-to-end test against a real rAthena login server.

### Security

Fixed during the release review (details in `docs/04-security.md`):

- API keys can no longer do more than the staff member who created them: scopes need the matching permission, the
  creator must still be active and hold it, and bans through a key never reach accounts of equal or higher rank.
- Second-factor codes have a per-account daily limit (20 wrong codes in 24 h) on top of the per-IP limit.
- Accounts with an unconfirmed e-mail address cannot add 2FA, passkeys or linked providers, and a password reset of
  such an account removes any that exist (pre-account takeover).
- The optional zrenderer service is pinned by digest and runs without root on its own internal network.

[Unreleased]: https://github.com/kxdrsrt/MidgardCP/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/kxdrsrt/MidgardCP/releases/tag/v0.1.0
