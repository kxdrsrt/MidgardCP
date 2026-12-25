# 09 – Deployment (Docker, Easypanel)

## 0. Umgesetzt (Stand 2026-11-26)

| Datei | Zweck |
|---|---|
| `docker/Dockerfile` | Multi-Stage: Frontend (Node 24, pnpm) → Rust-Build mit eingebettetem `dist/` (BuildKit-Cache) → `debian:trixie-slim` mit `git`, `ca-certificates`, `tini`; Benutzer `midgard` (10001), `/data`, `HEALTHCHECK`, Grants unter `/usr/share/midgardcp/companion` |
| `docker/docker-compose.yml` | Standalone: `midgardcp` + `postgres:17-alpine`, Konfiguration aus `docker/midgard.toml` (Vorlage `midgard.example.toml`) |
| `docker/easypanel/docker-compose.easypanel.yml` + `.env.example` | Easypanel-Compose-Service: Konfiguration inline (`configs.content`, Compose ≥ 2.23.1), alles Einstellbare als Env, keine `ports` (Domain → `midgardcp:8080`), bis zu zwei Realms |

Geprüft lokal (Docker 29, arm64): Image 316 MB; die Easypanel-Datei mit externem Netz `midgard-realms`, Dev-MariaDB
als `rathena-db`, Realm-Daten per Git aus dem öffentlichen `rathena/rathena`: Container `healthy`, Setup-Token im Log,
Setup über die API, danach `/setup` = 404, SPA mit CSP. Realm-DB beim Start aus, danach an → Probe nach 1 min `ok`.

**Bauen auf dem Spielserver:** Easypanel baut das Image auf dem Host. Ein Rust-Release-Build mit voller Parallelität
hat lokal die Dev-MariaDB per OOM-Kill beendet – auf dem Live-Server träfe das rAthenas Datenbank. Deshalb
`CARGO_BUILD_JOBS=2` als Standard (Build-Arg). Gemessen: Kalt-Build mit 2 Jobs in einem Container mit hartem
2-GB-Limit läuft durch, Spitze **1,42 GB** (cgroup `memory.peak`), 1 min 35 s (Apple M5 Pro). Der Host braucht also
≈ 1,5 GB frei – oder das fertige Image aus GHCR nehmen (§1a).

**Ressourcen im Betrieb (gemessen 2026-11-27, Container `linux/arm64`, Docker Desktop, zwei Realms mit ~6 200 Items
und ~1 000 Monstern):**

| Zustand | RAM (cgroup) |
|---|---|
| Nach dem Start | 15 MiB |
| Beide Realms geladen (Item-/Monster-DB im Speicher), Leerlauf | 52 MiB |
| Spitze unter Last (je 20 000 Anfragen, 50 gleichzeitig, sieben öffentliche Endpunkte) | 58 MiB |

Durchsatz im Container (Release, `ab -k -c 50`): Status 47 000/s, Itemsuche 18 000/s, Monstersuche 44 000/s, Rangliste
26 000/s, Online-Liste 30 000/s; p99 ≤ 6 ms. CPU im Leerlauf ≈ 0 (Jobs minütlich). Speicher wächst mit der Größe der
Item-/Monster-DB je Realm (≈ 7 MB dauerhaft je Realm dieser Größe), nicht mit der Spielerzahl. Image: 316 MB entpackt,
davon ≈ 110 MB `git` (für `data.source = "git"`) und 18 MB Programm.

Beim Messen gefunden und behoben: (1) Cache-Treffer warteten in einem fairen Tokio-Mutex hintereinander, während
derselbe Worker noch rechnete (Itemsuche 2 800/s, Server nur zu 65 % ausgelastet) → Treffer nur unter kurzem
synchronem Lock, beim Neuladen bekommen andere den letzten Wert (`stale-while-revalidate`); Itemsuche ×7, Ranglisten
×2,4. (2) Item- und Monster-DB hielten zusätzlich alle Rohwerte (24,5 → 7,1 MB je Realm; alle 14 429 Detailantworten
beider Realms vorher/nachher identisch). (3) glibc behielt die Ladespitze (~20 MB) in der Arena jedes Pool-Threads →
Spieldaten laden auf einem eigenen Thread. mimalloc (138 MiB) und jemalloc (165 MiB) waren hier schlechter als glibc.

**Anbindung der Realm-DBs (Beispiel: rAthena als eigener Compose-Dienst in Easypanel):**
1. Auf dem Host einmal `docker network create midgard-realms`.
2. In der Compose-Datei deines rAthena-Stacks dem Datenbank-Dienst das Netz mit eindeutigem Alias geben und das Netz
   als extern deklarieren:
   ```yaml
   services:
     db:
       networks:
         default: {}
         midgard-realms:
           aliases: [rathena-realm1-db]   # zweiter Realm: rathena-realm2-db
   networks:
     midgard-realms:
       external: true
   ```
   Erst nach Schritt 1 deployen (ohne das Netz schlägt `compose up` fehl).
3. `companion/sql/grants.sql` (Datenbankname und eigene Passwörter einsetzen) und `midgardcp_tables.sql` einmal je
   Realm-DB ausführen, z. B. `docker exec -i <db-container> mariadb -uroot -p ragnarok < grants.sql`.
4. MidgardCP-Umgebung: `REALM1_DB_HOST=rathena-realm1-db`; Realm-Daten (YAML, `conf/`) entweder als Mount
   (`data.source = "dir"`) oder per Git: `REALM1_GIT_URL=https://github.com/<du>/<rathena-fork>`,
   `REALM1_GIT_BRANCH=…`, bei privatem Repo `REALM1_GIT_TOKEN=<fine-grained, nur Contents: read>`. Realm 2 entsprechend,
   `REALM2_ENABLED=true`. Status-Ports so, wie Spieler sie erreichen: `REALM1_STATUS_LOGIN=<öffentliche IP>:6900`,
   `…_CHAR=…:6121`, `…_MAP=…:5121` (Prüfung per TCP alle 30 s; rAthenas `ddos_*`-Schutz zählt das nicht als Flut).
   Domain `cp.example.org` → Dienst `midgardcp`, Port 8080.
5. Optional: `companion/npc/midgardcp_pvp.txt` nach `npc/custom/` + Eintrag in `npc/scripts_custom.conf` (PvP-Ranking),
   `log_mvpdrop: yes` in `conf/import/log_conf.txt` (MVP-Ranking).
6. Setup-Token aus dem Log von `midgardcp` holen und `https://cp.example.org/setup` öffnen.

## 1. Image

Multi-Stage-`docker/Dockerfile` **[Plan; umgesetzt siehe §0, ohne cargo-chef (BuildKit-Cache-Mounts genügen) und
ohne `SQLX_OFFLINE` (keine `query!`-Makros)]**:

1. `frontend` – `node:<lts>-alpine`, `corepack enable`, `pnpm install --frozen-lockfile`, `pnpm build` → `frontend/dist`.
2. `chef` – `rust:<stable>-bookworm` + `cargo-chef`: Rezept erzeugen, Abhängigkeiten cachen.
3. `build` – `cargo build --release --locked -p midgard-server` mit `SQLX_OFFLINE=true` (Postgres-Query-Cache `.sqlx/`
   im Repo); `frontend/dist` wird per `rust-embed` eingebettet; Multi-Arch über `docker buildx` (amd64, arm64).
4. `runtime` – `debian:bookworm-slim` mit `git` und `ca-certificates` (für `data.source = "git"`; distroless hat kein
   git), Binary `/usr/local/bin/midgardcp`, eigener Benutzer ohne Root, `EXPOSE 8080`, `HEALTHCHECK` über
   `midgardcp healthcheck`.

Volumes: `/data` (Assets lokal, Themes, Git-Checkouts der Realm-Daten, Uploads). Konfiguration über Env
(`MIDGARD__…`) oder `/data/midgard.toml`.

**Client-Grafiken** (optional; sie stammen aus deinem Client, das Repo darf keine mitliefern): zwei Wege.

1. **Client-Ordner auf dem Server** (empfohlen, wenn er dort ohnehin liegt, z. B. der Master-Client von
   OpenThorPatcher): in `docker-compose.yml` read-only einhängen (`./client:/data/client:ro`) und in `midgard.toml`
   `[assets] client_dir = "/data/client"`, `item_info = [...]`, `auto_import = true` setzen. Unter **Verwaltung →
   Client-Grafiken** steht dann „Jetzt importieren“; mit `auto_import` übernimmt MidgardCP jede Client-Änderung (neue
   GRF, neue itemInfo) innerhalb von 10 Minuten selbst – Custom-Items inklusive.
2. **ZIP**: auf dem Rechner mit dem Client
   `midgardcp assets pack --client <Client> --out client-assets.zip --item-info System/iteminfo_import.lua …`
   (oder `scripts/extract-client-assets.sh` mit `rgrf`) und die ZIP unter **Verwaltung → Client-Grafiken** hochladen. Größer als 2 GiB?
`server.asset_upload_mb` erhöhen (bzw. `MIDGARD__SERVER__ASSET_UPLOAD_MB`); ein Reverse-Proxy davor braucht dieselbe
Grenze (nginx: `client_max_body_size`; Traefik, wie in Easypanel, begrenzt ohne Buffering-Middleware nicht). Ohne Browser geht es auch im Container:

```sh
docker compose exec midgardcp midgardcp assets import --client /data/client   # eingehängter Client
docker compose exec midgardcp midgardcp assets import --from /data/client-assets  # entpackte ZIP
```

Danach liegen die WebP-Dateien unter `/data/assets`; ein neuer Import ändert die Version, Browser laden neu.

**Charakterbilder (optional):** einmal `midgardcp assets render-resources --client <Client> --out
docker/zrenderer/resources` (≈ 4 GiB, davon 3 GiB Umhänge), dann `docker compose --profile preview up -d`; das beim
ersten Start geloggte zrenderer-Token als `ZRENDERER_TOKEN` setzen und in `midgard.toml` `[preview] zrenderer_url =
"http://zrenderer:11011"`, `token_env = "ZRENDERER_TOKEN"` eintragen. Die Compose-Datei pinnt das Image per Digest, startet
es als eigenen Nutzer (UID 5000, `zrenderer-init` übergibt ihm vorher die beiden Volumes), schreibgeschützt, ohne
Capabilities und in einem internen Netz nur mit `midgardcp` (kein Internet, kein Zugriff auf Postgres). In Easypanel:
Dienst aus demselben gepinnten Image mit denselben Mounts, ohne Domain und ohne veröffentlichten Port. Nach einem neuen Client die Ressourcen neu schreiben.

**Bilder über Cloudflare R2 / S3 (optional, [06](06-assets-and-rendering.md) §2):** spart dem Server den Bild-Traffic.
Für R2: im Cloudflare-Dashboard einen Bucket anlegen, unter *R2 → API-Tokens* einen Token mit „Object Read & Write“
nur für diesen Bucket, und den Bucket öffentlich machen (eigene Domain, z. B. `assets.example.org`, oder die
`r2.dev`-Adresse). In `midgard.toml` `[assets.s3]` mit `endpoint = "https://<Account-ID>.r2.cloudflarestorage.com"`,
`region = "auto"`, Bucket, `prefix`, Key-ID und `public_url = "https://assets.example.org/<prefix>"` eintragen, das
Secret als `S3_SECRET_ACCESS_KEY` setzen (Easypanel: `S3_ENABLED=true` und die `S3_*`-Variablen). AWS S3: ohne
`endpoint`, Region des Buckets. Nach dem Start lädt MidgardCP alle Bilder hoch (Log `assets.s3: … uploaded`); erst
wenn alle oben sind, zeigen die Seiten sie vom Bucket. Ein CDN davor muss den Query-String (`?v=`) im Cache-Schlüssel
behalten (Cloudflare-Standard). Ausschalten: Block entfernen bzw. `S3_ENABLED=false` – die Seiten nehmen sofort wieder
`/media`.

**KI-Assistent (optional):** `docker exec -i midgardcp midgardcp mcp` startet den MCP-Server (stdio, nur lesend;
`--allow-write` für Bann/Entbannen). Einrichtung und Tools: [07](07-ecosystem.md) §6.

## 1a. Fertiges Image (GHCR) und CI

**Image:** `.github/workflows/image.yml` baut bei jedem Push auf `main` und bei Tags `v*` ein Multi-Arch-Image
(`linux/amd64`, `linux/arm64`) nach `ghcr.io/kxdrsrt/midgardcp`:

| Tag | Wann |
|---|---|
| `edge` | jeder Push auf `main` |
| `1.2.3`, `1.2`, `latest` | Tag `v1.2.3` |
| `sha-<kurz>` | jeder Build |

Jede Plattform baut nativ (arm64 auf GitHubs `ubuntu-24.04-arm`, ohne Emulation; diese Runner gibt es kostenlos nur
für öffentliche Repositories), wird per Digest gepusht und dann unter den Tags zu einem Index zusammengeführt.
BuildKit hängt SBOM und Provenance (`mode=max`) an; der Index wird mit cosign signiert (keyless über GitHub-OIDC, kein
Schlüssel im Repo). Nach dem ersten Push ist das Paket in GitHub privat: unter *Packages → midgardcp → Package
settings* auf „Public“ stellen und mit dem Repository verknüpfen.

Nutzen statt auf dem Spielserver bauen (spart ≈ 1,5 GB RAM-Spitze und die Build-Zeit):

```sh
MIDGARD_IMAGE=ghcr.io/kxdrsrt/midgardcp:0.1 docker compose pull midgardcp
MIDGARD_IMAGE=ghcr.io/kxdrsrt/midgardcp:0.1 docker compose up -d        # ohne --build
```

Die Compose-Dateien haben `build` und `image`; Compose zieht ein Image aus der Registry, bevor es baut (geprüft mit
Docker Compose v2), nur `--build` erzwingt das Bauen. In Easypanel genügt also die Variable `MIDGARD_IMAGE` in der
Umgebung – im Deploy-Log steht dann „Pulling“ statt „Building“; startet Easypanel mit `--build`, den `build:`-Block
aus der Compose-Datei entfernen. Für Updates `docker compose pull midgardcp` (ein schon vorhandenes Tag wird sonst
nicht neu gezogen) oder ein festes Versions-Tag erhöhen. Prüfen, dass ein Image wirklich aus diesem Repository stammt:

```sh
cosign verify ghcr.io/kxdrsrt/midgardcp:0.1 \
  --certificate-identity-regexp '^https://github\.com/kxdrsrt/MidgardCP/\.github/workflows/image\.yml@' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
docker buildx imagetools inspect ghcr.io/kxdrsrt/midgardcp:0.1 --format '{{ json .SBOM }}'   # Stückliste
```

**Release:** ein Tag `v1.2.3` baut das Image (oben) und legt mit `.github/workflows/release.yml` ein GitHub-Release an;
die Notizen kommen aus dem Abschnitt `## [1.2.3]` in `CHANGELOG.md` (fehlt er, schlägt der Job fehl).

**CI:** `.github/workflows/ci.yml` bei jedem Push und Pull-Request – Frontend (Build, Lint, Tests, API-Typen passend zu
`docs/openapi.json`), `cargo deny`, Rust (`fmt`, `clippy -D warnings`, alle Tests mit Postgres und MariaDB aus
`docker/docker-compose.dev.yml`) und der E2E-Test (`scripts/e2e.sh`: Browser bis zum Login am echten rAthena-
Login-Server). Die Spielbäume kommen aus öffentlichen Quellen: `rathena/rathena` und `kxdrsrt/OdinGuard`, beide per
Commit gepinnt (`RATHENA_REF`, `ODINGUARD_REF`) und von `scripts/ci-game-trees.sh` dorthin gelegt, wo die Dev-Umgebung
sie erwartet (`../ro-xAthena-HR`, `../ro-xAthena-M-LR` – nur die Standardnamen der Dev-Umgebung für zwei rAthena-Bäume,
lokal per `RATHENA_HR`/`RATHENA_MLR`/`RATHENA_DIR` änderbar –, `../ro-OdinGuard`). Actions sind per Commit-SHA gepinnt; Dependabot
hält sie, Cargo und npm wöchentlich aktuell. Lokal geprüft: `actionlint` (mit shellcheck) ohne Befund, die komplette
Testsuite grün gegen upstream-rAthena in einem eigenen Compose-Projekt, upstream-rAthena baut als Login-Server-Image.

## 2. `docker/docker-compose.yml` (Standalone)

Dienste: `midgardcp` (Port 8080), `postgres:17-alpine` (Volume, Healthcheck `pg_isready`), optional `zrenderer`
(Profil `preview`). Realm-MariaDBs sind extern (eigene rAthena-Stacks).

**Postgres neben rAthena:** Ja, das ist der vorgesehene Betrieb. MidgardCP braucht Postgres nur für sich selbst; die
rAthena-Server bleiben bei MariaDB. In Easypanel ist Postgres ein eigener Dienst (oder Teil der MidgardCP-Compose-Datei).

## 3. Easypanel (Ubuntu 24.04 Root-Server)

Schritt für Schritt (getestet mit Easypanel auf Ubuntu 24.04, Docker Compose ≥ 2.23.1):

1. **Projekt** anlegen (oder das Projekt deiner rAthena-Dienste nehmen) und auf dem Host einmal
   `docker network create midgard-realms` ausführen; die Realm-Datenbanken wie in §0 an dieses Netz hängen.
2. **Dienst „Compose“** `midgardcp` anlegen. Quelle: dieses Git-Repository (oder ein Fork), Build-Pfad
   `/docker/easypanel`, Compose-Datei `docker-compose.easypanel.yml`.
3. **Umgebung:** Inhalt von `docker/easypanel/.env.example` in den Umgebungs-Editor kopieren und ausfüllen. Mindestens:
   `PUBLIC_URL`, `MIDGARD_SECRET_KEY` (`openssl rand -base64 32`), `POSTGRES_PASSWORD`, `SMTP_URL`, `MAIL_FROM`,
   `REALM1_*`. Fertiges Image statt Bauen auf dem Spielserver: `MIDGARD_IMAGE=ghcr.io/kxdrsrt/midgardcp:0.1` (§1a).
4. **Domain:** unter „Domains“ die Domain auf Dienst `midgardcp`, Port `8080` zeigen lassen; TLS macht Easypanel
   (Traefik). `security.trusted_proxies = ["10.0.0.0/8"]` ist in der Easypanel-Datei gesetzt (Traefik hat dort keine
   feste Adresse); ohne Eintrag teilten sich alle Besucher die Rate-Limits der Proxy-Adresse.
5. **Deploy**, dann im Log des Dienstes `SETUP TOKEN` suchen und `<PUBLIC_URL>/setup` öffnen (Token 24 h gültig; ein
   Neustart erzeugt einen neuen, solange kein Administrator existiert).
6. **Grants** je Realm-Datenbank (§0 Schritt 3), danach Staff → Realms: der Prober meldet, was der Realm kann.

Hinweise:
- Die MariaDB-Ports der Realms werden **nicht** öffentlich; MidgardCP erreicht sie nur über das interne Netz.
- Postgres läuft im MidgardCP-Compose (Volume) oder als Easypanel-Postgres-Dienst (dann Backups über Easypanel).
- Realm-Daten ohne Mount: Quelle `git` mit einem nur lesenden Token für genau das eine Repository.
- Updates: neues Image-Tag setzen oder „Deploy“ (zieht `MIDGARD_IMAGE` neu); Migrationen laufen beim Start.

## 4b. Master-Konto und Wegwerf-Adressen

Jede Registrierung (Formular, Discord/Google/Apple, Steam) fragt Benutzername und Passwort ab; der Name (3–30 Zeichen: Buchstaben, auch
lateinische mit Akzent wie ä é ñ, Ziffern, einzelne Leerzeichen und `. _ -`) ist der Login-Name des Master-Kontos (bei angeschlossenem Forum auch dessen Anzeigename).
Der Spiel-Client nimmt als Namen nur 4–23 Zeichen aus `A-Z a-z 0-9 _`; passt der Benutzername dazu, heißen die Spielkonten genauso, sonst wird beim
Registrieren ein eigener Spielkonto-Name verlangt (`game_username`). Sobald die E-Mail-Adresse bestätigt ist, entsteht je Realm mit
`signup_game_account = true` (Standard) ein Spielkonto mit diesem Namen und dem Master-Passwort (oder einem eigenen Spiel-Passwort, wenn das Master-Passwort
nicht zu rAthena passt: 4–23 druckbare ASCII-Zeichen ohne Leerzeichen). Bis dahin wartet das Passwort mit dem Server-Schlüssel versiegelt in `account.signup_secret`;
ein Realm ohne Schreibzugriff oder mit schon vergebenem Namen wird übersprungen (Spielkonto per Hand anlegen). Ein freier Name wird gegen MidgardCP **und**
alle betroffenen Realms geprüft. Anmeldung geht mit Adresse oder Benutzername. Ältere Konten haben keinen Benutzernamen.

**Spielgruppen (`login.group_id`):** Die CP-Rolle (`admin`, `gm`, …) gibt Rechte im CP, die Spielgruppe steht davon getrennt in der Spiel-DB. Zwei Wege: (1) Mit der Berechtigung `game.groups` (Rolle `admin` hat `*`) setzt Staff die Gruppe auf der Konto-Seite oder unter Staff → Spielkonten (findet auch Konten ohne Master-Konto), mit Pflicht-Grund im Verlauf; Wirkung beim nächsten Login. Gruppen ab `gm_group_min` darf nur ein Administrator vergeben oder wegnehmen. (2) Im `[[realm]]` `role_groups = { admin = 99, gm = 40 }` (Rolle → Gruppe, braucht den Schreibzugriff): Ändern sich die Rollen eines Master-Kontos, folgen seine Spielkonten dort (hoch, runter, auf 0 wenn keine gemappte Rolle mehr da ist); beim Verknüpfen oder Anlegen eines Spielkontos wird es nur angehoben. Gruppen, für die keine Rolle steht (z. B. von Hand gesetzte), bleiben unberührt. `groups = [{ id = 99, name = "Supreme Admin" }]` benennt Nummern in der Oberfläche.

**Wer ist online / Spielerzahl:** Konten mit `group_id ≥ gm_group_min` (Standard 10) bleiben aus Ranglisten, „Wer ist online“ und der Spielerzahl draußen. Vor dem Start sind Tester oft Administratoren (`group_id` 99): `online_hides_gm = false` im `[[realm]]` zählt und zeigt sie trotzdem (Ranglisten und Ban-Schutz bleiben bei `gm_group_min`); zum Start wieder entfernen.

**Drei Spielkonten, ID-Blöcke:** Pro Master-Konto und Realm sind bis zu `max_game_accounts_per_realm` (Standard 3) Spielkonten möglich: eins bei der Registrierung, zwei weitere unter „Spielkonten“. Jedes Master-Konto hat eine fortlaufende Nummer (`account.master_no`) und besitzt einen Block aus drei aufeinanderfolgenden Spielkonto-IDs: `game_account_id_base + 3 × (Nummer − 1) + Slot` (Standard-Basis 2000000, in jedem Realm gleich). Die Reservierung liegt nur im CP, keine Platzhalter-Zeilen in der Spiel-DB. Hat von Hand angelegtes Konto die ID schon belegt, bekommt das Spielkonto eine normale ID (Warnung im Log). Staff finden Konten über die Spielkonto-ID oder `#<Nummer>`; das Konto-Detail zeigt Nummer und IDs. Eigener Spielkonto-Name/-Passwort ist Pflicht, wenn Benutzername oder Passwort nicht zum Spiel passen (das Formular zeigt dann eine Hinweisbox und markiert das Feld mit `*`).

`[security]`: `block_disposable_email` (Standard an; eingebaute Liste mit rund 10 000 Wegwerf-Domains aus disposable-email-domains, CC0),
`email_domain_block = ["spam.example"]` (auch Subdomains), `email_domain_allow = ["mail.tm"]` (Ausnahmen). Gilt bei jeder Registrierung und bei Adressen von Providern. `unverified_account_days` (Standard 7, 0 = nie): eine Registrierung, deren Adresse niemand bestätigt hat, wird nach so vielen Tagen gelöscht (stündlicher Lauf, Audit-Eintrag `account.purged_unverified`); Benutzername und Adresse sind dann wieder frei. Konten mit Anmelde-Anbieter, Spielkonto, Rolle oder Buchung bleiben immer.

## 4a. Anmeldung für andere Seiten (SSO, z. B. Forum)

MidgardCP ist auf Wunsch der OAuth-2.0-Anbieter für eigene Seiten (Authorization-Code-Flow, PKCE S256). Wer ein MidgardCP-Konto mit bestätigter
E-Mail-Adresse hat, meldet sich im Forum mit einem Klick an, das Forum legt beim ersten Mal das Konto an. Pro Seite ein Eintrag:

```toml
[[sso.client]]
id = "forum"                                   # a-z 0-9 - _
redirect_uris = ["https://board.example.org/auth/generic"]   # exakt, https (http nur localhost)
secret_env = "SSO_FORUM_SECRET"                # oder secret_file; mind. 32 Zeichen zufällig
```

**Kein zweiter Login:** Der Footer-Link zum Forum zeigt für Angemeldete auf `GET /sso/go` (leitet auf die `start_url` des ersten Clients, optional `?client=<id>`); das Forum schickt direkt zu `/sso/authorize` und kommt mit Code zurück. Wer im Forum selbst auf „Log in“ klickt, wird beim bestehenden MidgardCP-Login ebenfalls ohne Passwort angemeldet.

Endpunkte (außerhalb von `/api/v1`): `GET /sso/authorize`, `POST /sso/token` (Client-ID/Secret per Basic oder Formular), `GET /sso/userinfo` (u. a. `name` und `picture`, das Profilbild als absolute URL), `GET /sso/profile/{handle oder id}` (JSON mit `name`, `avatar`, `avatar_url`, öffentlich; `410` für ein gelöschtes Konto, `404` für ein gesperrtes oder unbekanntes – die Seite beendet dann die Anmeldungen der Person bzw. entfernt deren Daten) und `GET /sso/avatar/{handle oder id}` (das Bild). Eine Seite, die das Profil später abgleichen will (Anzeigename, Profilbild), fragt `/sso/profile/<handle>` ab; `avatar` ändert sich mit jedem neuen Bild.
`userinfo` liefert `sub` (Konto-ID), `handle` (stabil, `bro-` + die letzten 12 Hex-Zeichen der Konto-ID, also der Zufallsteil der UUIDv7; forumtauglicher Benutzername), `name` (Anzeigename), `email`,
`email_verified`, `locale`. Wer nicht angemeldet ist, wird zu `/login` geschickt; die Anfrage wartet 15 Minuten in einem versiegelten Cookie und
wird fortgesetzt, sobald `/me` erreicht ist (auch nach Magic-Link oder 2FA). Codes gelten 60 s und einmal, Access-Tokens 10 min; nichts wird
gespeichert (Siegel mit dem Server-Schlüssel). Konten mit unbestätigter Adresse bekommen keinen Code.

Flarum 2: Erweiterung `luzzardik/flarum-ext-oauth-generic` (Anbieter „generic“, Weiterleitungs-URI `<forum>/auth/generic`); Einstellungen:
Autorisierung `<cp>/sso/authorize`, Token `<cp>/sso/token`, Benutzerinfo `<cp>/sso/userinfo`, Benutzer-ID `handle`, Anzeigename `name`,
E-Mail `email`, alle drei „Force“-Felder `1` (Konto wird ohne Zwischenschritt angelegt). Lokale Registrierung im Forum danach abschalten
(`allow_sign_up = 0`), sonst könnte jemand ein Forum-Konto mit fremder Adresse vorab anlegen.

### „Registrieren“-Knopf der anderen Seite

Mit `start_url` am Eintrag (`start_url = "https://board.example.org/auth/generic"`) gibt es `GET /sso/signup?client=<id>`: öffnet die
Registrierung hier und führt nach Registrierung und Anmeldung zurück zur Anmeldung der Seite (der Zustand wartet 15 Minuten in demselben
Cookie). Der „Sign Up“-Knopf der Seite zeigt auf diese Adresse. Nach jeder Anmeldung lädt die Web-App `/me` als ganze Seite, damit eine
wartende Anfrage fortgesetzt wird.

## 4c. Aussehen: Mails, Link-Vorschau, Banner

* **Mails** sind multipart (vollständiger Text und HTML). `[mail.brand]`: `name`, `logo_url` (absolute URL), `logo_width`, `header_color`,
  `accent_color`, `accent_text_color`, `[[mail.brand.links]]` mit `label`, `url` und `icon` (`discord`, `github`, `forum`, `panel` oder eine
  Bild-URL). Die Fußzeile trägt den Hinweis auf die Marke von Gravity und „Made by Chuu“; beides gehört zum Programm und ist nicht einstellbar.
* **Link-Vorschau** (Discord, Telegram, soziale Netze): die Seite liefert Titel, Slogan und `og:`/`twitter:`-Tags aus den Website-Einstellungen.
  Das Bild: `server.preview_image_url` (1200×630), sonst das Banner, sonst das Logo. Plattformen merken sich das Bild; bei einer Änderung eine neue
  Datei-URL nehmen.
* **Banner**: JPEG über Staff → Website. Ein **animiertes** Banner (WebP) legt der Betreiber als `<data>/assets/site/hero-<Zahl>.webp` ab und trägt
  den Namen in `site_setting` (Schlüssel `site`, Feld `hero`) ein. `scripts/animate-banner.py` macht aus einem transparenten Logo ein
  solches Banner (Flammen oben wehen, Funken steigen auf, die Schrift bleibt ruhig). Ein animiertes WebP lässt sich nicht pausieren.
* **CDN**: ein Cache, der `Cache-Control` überschreibt (Cloudflare: 4 Stunden), würde ein geändertes Theme lange zeigen; der Link auf
  `/theme.css` trägt deshalb `?v=<Prüfsumme>`. Dateien unter `/media/site/` haben pro Änderung einen neuen Namen.

## 4. Upgrades und Backups

- Postgres-Migrationen laufen beim Start (Advisory-Lock, nur eine Instanz migriert); Down-Migrationen gibt es nicht →
  vor jedem Upgrade Backup (Hinweis im Admin-UI mit Datum des letzten Backups, wenn bekannt).
- Backup = Postgres plus Volume `/data` (Assets, Themes, Uploads; Realm-Daten aus Git lassen sich neu holen). Das
  Image enthält kein `pg_dump`; das Postgres-Image schon:
  `docker compose exec -T postgres pg_dump -U midgard -Fc midgard_cp > midgard_cp-$(date +%F).dump`,
  zurück mit `docker compose exec -T postgres pg_restore -U midgard -d midgard_cp --clean --if-exists < <Datei>`
  (bei gestopptem `midgardcp`; geprüft mit Postgres 17). In Easypanel: Backups des Postgres-Dienstes einschalten.
  Die rAthena-Datenbanken sichert ihr eigener Stack; MidgardCP ändert dort nur seine Companion-Tabellen und die
  aufgezählten Schreibzugriffe ([02](02-rathena-integration.md)).
- Release-Notes mit „Breaking“-Abschnitt; Konfigurationsschema versioniert (`config_version`).

## 5. Lokale Entwicklung (macOS)

- `docker/docker-compose.dev.yml`: Postgres 17, MariaDB 11 mit rAthena-`main.sql`/`logs.sql`/`web.sql` + Testdaten
  (Seed-Skript: 3 Konten, 10 Chars, Gilde, Lager, Mails), Mailpit (SMTP-Testpostfach).
- Backend: `cargo watch -x 'run -p midgard-server -- serve'`; Frontend: `pnpm dev` mit Proxy `/api` → `:8080`.
- Echte rAthena-Server für Ende-zu-Ende-Messungen: `scripts/rathena-image.sh` baut Login/Char/Map aus einem rAthena-Checkout.
- `CARGO_TARGET_DIR=~/build/midgardcp` (wie bei RustyGRF, Bauverzeichnis außerhalb des Projekts).
