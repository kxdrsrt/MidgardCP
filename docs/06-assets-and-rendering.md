# 06 – Assets und Charaktervorschau

## 1. Ziel

Alle Bilder (Item-Icons, Item-Kollektionsbilder, Mob-Sprites/-Animationen, Kartenbilder, Gildenembleme,
Charaktervorschauen) kommen aus dem eigenen Asset-Speicher. Keine Hotlinks zu Divine Pride (API braucht Key) oder
anderen Seiten. MidgardCP liefert **keine** Gravity-Daten aus; der Betreiber importiert sie aus seinem Client.

## 2. Speicher

**Umgesetzt (Release 0.1.0):** Quelle ist immer das Volume (`<data_dir>/assets`, siehe §3); optional spiegelt
MidgardCP die Bilder in einen S3-kompatiblen Bucket (AWS S3, Cloudflare R2, MinIO, SeaweedFS), und Browser laden
Item-Icons, Item-Bilder, Monster und Minimaps von dort (`[assets.s3]`, `src/asset_mirror.rs`, `src/s3.rs`).

- **Warum Spiegel statt Speicher im Bucket:** Import und Einzelupload brauchen ohnehin Dateien (atomarer Ordnertausch,
  CLI-Import im Container); die Bilder sind klein (Referenz-Client ≈ 320 MB, 31 000 Dateien). Der Bucket spart dem
  Server den Bild-Traffic und kann hinter einem CDN liegen.
- **Ablauf:** alle 30 s ein Durchgang (ohne Änderung nur Hashes vergleichen); Schlüssel `<prefix>/<art>/<id>.webp`
  wie unter `/media`, mit dem Bild, das Browser sehen (eigenes Bild vor importiertem). Nur geänderte Dateien werden
  hochgeladen (BLAKE2s-Hash je Datei in `assets/.mirror.json`, überlebt Importe), verschwundene gelöscht; 16
  gleichzeitig. Fehler: Rest bleibt erhalten, nächster Versuch mit wachsender Pause (bis 15 min).
- **Umschalten:** `/api/v1/assets` nennt `media_base` – den Bucket erst, wenn er die **aktuelle** Asset-Version
  vollständig hat; während eines Imports oder nach einem Fehler weiter `/media`. Nie ein fehlendes Bild.
- **Objekte:** `Content-Type: image/webp`, `Cache-Control: public, max-age=31536000, immutable`. Jede URL trägt
  `?v=<Version>`; ein CDN muss den Query-String im Cache-Schlüssel behalten (Cloudflare-Standard).
- **Signatur:** eigener kleiner Client (PUT/DELETE, AWS SigV4, path-style bei eigenem Endpoint), Unit-Test gegen eine
  mit botocore berechnete Signatur; keine zweite HTTP-Bibliothek.
- Gildenembleme (aus der Realm-DB), Banner/Logo/Schrift und Charakterbilder bleiben auf dem Server.
- **Gemessen** (lokal, SeaweedFS mit echter Signaturprüfung, Referenz-Client): 30 929 Bilder in ≈ 12 s gespiegelt,
  danach lädt die Item-/Monster-/Kartenseite alle Bilder vom Bucket, ohne CSP-Fehler.

## 3. Import-Wege

| Weg | Voraussetzung | Ergebnis |
|---|---|---|
| **A: ZIP-Upload** (Standard) | ZIP mit Ordnern `item/`, `collection/`, `mob/`, `map/` (PNG/BMP/GIF, Name = ID oder Aegis-Name) + optional `iteminfo.lua` (Text) | Konvertierung nach WebP, Atlas, Katalog |
| **B: Einzelupload** im Admin-UI | – | Ersetzen/ergänzen einzelner Icons (Custom-Items) |
| **C: Client-Import mit RustyGRF** (umgesetzt, immer enthalten) | Client-Ordner mit `DATA.INI` (Mount `/data/client`, read-only) oder lokal per CLI und Upload des Ergebnisses | Icons aus `data/texture/유저인터페이스/item/`, Kollektionen aus `…/collection/`, Mob-Sprites (SPR/ACT gerendert), Minimaps aus `…/map/`, Item-Namen/-Beschreibungen aus `System/itemInfo*.lub` (Dekompilierung), Paperdoll-Ressourcen |

**Warum keine Grafiken im Repo:** Icons, Sprites, Minimaps und Item-Texte sind Werke von Gravity (Client-Daten). Ein
MIT/Apache-Repo darf sie nicht weitergeben, auch FluxCP liefert keine mit. MidgardCP holt sie deshalb aus dem Client des
jeweiligen Servers – der Betreiber hat ihn ohnehin, und so stimmen auch Custom-Items. Gespeichert wird alles als Dateien
im Volume (`<data_dir>/assets`: WebP, `item-text.json`, `manifest.json`), nicht in der Datenbank; es übersteht Neustarts
und Updates des Containers.

**Umgesetzt (2026-11-26): Variante C ohne Feature-Schalter.** `midgard-assets::client` liest einen Client-Ordner direkt
über RustyGRF (`rgrf-core`, `rgrf-formats`, Git-Abhängigkeit auf eine feste Revision, siehe [07](07-ecosystem.md) §1):
`DATA.INI` (niedrigster Index gewinnt), alle Archive, lose Dateien in `data/` nur, wenn kein Archiv die Datei hat (so
misst RustyGRF den Client). Daraus entsteht genau der Ordner, den der Import liest: Item-/Kollektions-/Kartenbilder,
Monster-Standbilder (ACT/SPR gerendert wie `rgrf act render --action 0 --frame 0`, parallel), `datainfo` und itemInfo
(kompiliertes Lua dekompiliert, Strings byte-genau über Latin-1, sodass `encoding` wie bei Textdateien gilt). Drei Wege:

- `midgardcp assets pack --client <Client> --out client-assets.zip --item-info System/iteminfo_import.lua …` auf dem
  Rechner mit dem Client → ZIP unter Verwaltung → Client-Grafiken hochladen (ersetzt Skript und `rgrf`).
- `midgardcp assets import --client <Client> [--item-info …]` importiert direkt (lokal oder im Container).
- `[assets] client_dir` (Client-Ordner read-only eingehängt, z. B. der Master-Client des Patchers): Staff-Seite zeigt
  Archive, itemInfo-Kette und ob sich der Client seit dem letzten Import geändert hat, Button „Jetzt importieren“; mit
  `auto_import = true` prüft der Server eine Minute nach dem Start und dann alle 10 Minuten `DATA.INI`, Größe und
  Änderungszeit jedes Archivs und der itemInfo-Dateien (`assets/client-source.json`) und importiert bei Änderungen
  selbst. Lose Dateien in `data/` werden dabei nicht beobachtet.

**Gemessen** (Referenz-Client, 4 GRFs, Debug-Build): Import direkt aus dem Client 98 s, **byte-gleich** mit dem
Weg über Skript + ZIP (13 570 Icons, 13 570 Bilder, 968 Karten, 2 821 Monster, `item-text.json`); `assets pack` 50 s (Debug)
bzw. **23 s im Docker-Image** (Linux, Release, Client read-only eingehängt), ZIP 153 MiB. Dabei gefunden: Kurze CP949-Ressourcennamen sind zufällig gültiges UTF-8 (회 = C8 B8 = „ȸ“); als UTF-8 gilt
ein Ressourcenname jetzt nur, wenn er ASCII ist oder Hangul enthält.

**Umgesetzt (Stand 2026-11-26, Item-Icons vorgezogen aus M5):** Import aus einem **entpackten Client-Ordner** – das
funktioniert mit jedem GRF-Werkzeug, RustyGRF ist nicht Pflicht:

```sh
# rgrf, GRFs in DATA.INI-Reihenfolge; itemInfo-Dateien mit der gewinnenden zuerst (.lub wird dekompiliert)
scripts/extract-client-assets.sh <Client mit DATA.INI> /tmp/client-assets \
  <Client>/System/iteminfo_import.lua <Client>/System/itemInfo_kro.lua
# dann entweder /tmp/client-assets.zip unter Verwaltung → Client-Grafiken hochladen, oder lokal:
midgardcp assets import --from /tmp/client-assets   # liest iteminfo/NN-*.lua; --item-info überschreibt
```

**ZIP-Upload (umgesetzt 2026-11-26):** Die Staff-Seite `/admin/assets` (`site.manage`) zeigt den Bestand und nimmt die
ZIP des Skripts an (XHR mit Fortschritt, Abbrechen; Zeichensatz wählbar). Der Server streamt sie nach
`<data_dir>/tmp/`, entpackt nur `data/texture/유저인터페이스/{item,collection,map}/*.bmp`, `mob/*.png`,
`datainfo/*.lua` und `iteminfo/*.lua` (ein Ordner darüber wird entfernt, `\` wird `/`; Namen UTF-8 oder CP949; absolute
Pfade, Laufwerke und `..` werden verworfen; höchstens 400 000 Einträge und 4 GiB entpackt, gezählt an den geschriebenen
Bytes) und importiert im Hintergrund. Ein Import ist immer vollständig: Er baut in `assets/.staging-*`, tauscht jede Art
per Umbenennen aus und schreibt das Manifest zuletzt (temporäre Datei + Umbenennen); eine Art, die der Quelle fehlt,
wird entfernt, damit Manifest und Dateien übereinstimmen. `site/` (Banner) bleibt unberührt. Ein Import zur Zeit (409),
Audit `admin.assets_import`.

- Zuordnung Item-ID → `identifiedResourceName` aus den `itemInfo`-Dateien (erste Datei gewinnt, wie im Client die
  Import-Datei); Namen sind CP949 und werden dekodiert, Dateinamen ohne Groß/Klein verglichen. Kompilierte `.lub`
  vorher dekompilieren (`rgrf`, MCP `grf_lua_decompile`).
- **Monsterbilder:** das Skript entpackt `sprite/몬스터/*.{spr,act}` und rendert jedes Sprite einmal mit
  `rgrf act render` (Aktion 0 = stehend nach Süden, Bild 0; ~0,1 s je Sprite, parallel) nach `mob/<sprite>.png`, dazu
  `datainfo/npcidentity` und `jobname` (dekompiliert; eigene GRFs liefern sie oft schon als Klartext unter `.lub`).
  Der Import ordnet Monster-ID → Sprite wie der Client zu (mehrere IDs teilen ein Sprite, z. B. Event-Poring) und
  schreibt `mob/<id>.webp` **[gemessen 2026-11-26, Referenz-Client: 1 755 Sprites gerendert, 2 821 Monster-IDs mit
  Bild; Referenz-Fork Pre-Renewal 964 von 1 036 Monstern – 65 sind 3D-Modelle (`.gr2`: Wächter, Schatztruhen, Emperium), 7
  Custom-Monster (20400–20405, 20574) fehlen in der `npcidentity` des Clients]**.
- Ergebnis: `<data_dir>/assets/item/<id>.webp` (24×24), `…/collection/<id>.webp`, `…/mob/<id>.webp`, `…/map/<karte>.webp` (Minimap aus
  `유저인터페이스/map/`, nur einfache Kartennamen; Referenz-Client: 968), `manifest.json` (Version) und
  `item-text.json` (Name, Beschreibung mit `^RRGGBB`-Farbcodes, Slots – für die Item-Seiten). Im Lua gilt bei doppeltem
  Feld das letzte; unübersetzte kRO-Einträge (`{ "..." }`, im Referenz-Client 8 041 von 14 714) gelten als „keine
  Beschreibung“. Namen/Beschreibungen sind UTF-8 oder `--encoding` (Standard `euc-kr`; z. B. `windows-1252` für
  bRO-/iRO-Übersetzungen); Ressourcennamen bleiben immer CP949.
- Auslieferung unter `/media/{item,collection,mob}/<id>.webp` und `/media/map/<karte>.webp` (nur Ziffern bzw. Kartennamen, kein Pfad hinaus); mit `?v=<Version>`
  ein Jahr `immutable`, sonst `no-cache` + ETag. `/api/v1/assets` nennt Version und Anzahl.
- Frontend `<ItemIcon>`: nur ganzzahlige Skalierung (24/48 px, `image-rendering: pixelated`), ohne Icon ein ruhiger
  Platzhalter gleicher Größe (kein Layoutsprung).
- **Gemessen** am Referenz-Client: Entpacken 1,2 s (17 831 BMP), Import 31 s (Debug-Build): 14 714 Items in
  itemInfo → 13 570 Icons, 13 570 Kollektionsbilder, 1 144 ohne Bilddatei in allen GRFs. Icons zusammen 9,0 MB
  (Ø 693 B), Bilder 79 MB. Von 29 366 Items in HRs `item_db` haben 13 048 ein Icon – die übrigen kennt der
  2018er-Client gar nicht (nicht in itemInfo), sie zeigen ingame ebenfalls kein Bild.
- **Einzelupload (umgesetzt 2026-11-26):** Auf derselben Staff-Seite unter „Eigene Bilder“ ein Bild je Item-Icon
  (`item`, ≤ 64×64), Item-Bild (`collection`, ≤ 256×256) oder Monster (`mob`, ≤ 512×512) hochladen: PNG, BMP, GIF
  oder WebP bis 2 MiB, Maße werden vor dem Dekodieren geprüft; ohne Alphakanal wird Magenta transparent wie im
  Client. Ablage `assets/custom/<art>/<id>.webp`, Auslieferung vor dem importierten Bild; ein Client-Import ersetzt
  den Ordner nie. Löschen zeigt wieder das importierte Bild. Jede Änderung erhöht die Manifest-Version (immer größer
  als die letzte), `custom` zählt die eigenen Bilder, `imported_at` bleibt der Zeitpunkt des letzten Client-Imports.
  Die Seite zeigt zur ID den Namen aus dem gewählten Realm. Audit `admin.picture_uploaded` / `admin.picture_removed`.
- Offen: Atlas für lange Listen (erst messen). S3/R2: §2.

Item-Texte: rAthena-YAML liefert `Name` (englisch); `itemInfo` liefert Anzeige-Name, Beschreibung (mit `^RRGGBB`-
Farbcodes → in sichere Spans übersetzt), `slotCount`, `ClassNum` (Sprite-ID für Waffen/Headgears). Custom-Items ohne
Client-Daten → Fallback-Icon + YAML-Name.

## 4. Bildverarbeitung

- BMP mit Magenta-Transparenz (`#FF00FF`) → Alpha; Paletten-SPR → RGBA (`rgrf-formats::spr`).
- Ausgabe WebP lossless (kleine Icons: ca. 30–60 % kleiner als PNG **[vermutet, messen]**), zusätzlich ein Atlas pro
  1 000 Icons (CSS-Sprite + JSON-Koordinaten) für lange Listen; Einzelbilder bleiben für Detailseiten.
- Mob-Animationen: Idle- und Walk-Aktion als animiertes WebP (Frames aus `rgrf-formats::render`), Standbild als Fallback.

## 5. Charaktervorschau (Paperdoll)

**Eingabe (Look):** `class` (Job-ID), `sex`, `hair`, `hair_color`, `clothes_color`, `head_top/mid/bottom` (View-IDs),
`robe` (Garment), `weapon`, `shield`, optional `body` (Outfit, Spalte `body` in `char`), Richtung/Aktion.

**Auflösung (wie zrenderer `RESOLVER.md`, MIT):**
- Job-ID → Sprite-Name über `jobidentity.lub` + `jobname`/`spriterobename`-Tabellen; Doram-Sonderpfade.
- Head: `data/sprite/인간족/머리통/{남|여}/{hair}_{남|여}.spr`; Palette `data/palette/머리/머리{hair}_{sex}_{color}.pal`.
- Headgear: View-ID → `accessoryid.lub`/`accname.lub` → `data/sprite/악세사리/{sex}/{sex}{name}.spr`.
- Garment: `spriterobename.lub`, Weapon: `weapontable.lub`; Body-Palette für `clothes_color`.
- Zeichenreihenfolge und Verankerung (Head am Body-Anker, Headgear am Head-Anker), Richtungsabhängige Layer-Reihenfolge
  (Garment vor/hinter dem Körper je Richtung, `spreditinfo`/`offsetitempos`).

**Umsetzung, zwei Stufen:**
1. **M5: zrenderer-Sidecar (optional).** MIT, HTTP-API (`POST /render`, Token), Docker-Image vorhanden. MidgardCP
   ruft ihn mit dem Look auf, speichert das Ergebnis im Asset-Store (Schlüssel = Hash des Looks). Schnellster Weg zu
   korrekten Bildern; braucht entpackte Client-Daten im Sidecar.
2. **M9 (nach v1): eigener Renderer in Rust** auf Basis von `rgrf-formats::render::render_parts` (rendert bereits mehrere ACT/SPR
   mit Anker-Bindung) + neuem Resolver-Modul (Lua-Tabellen über `rgrf-formats::lua_table`/`luadec`). Ziel: pixelgleich
   zu zrenderer bei 20 Referenz-Looks (Abnahme). Der Resolver gehört nach RustyGRF (siehe [07-ecosystem.md](07-ecosystem.md)),
   damit RustyGRF-GUI und MidgardCP ihn teilen.

**Cache:** Vorschau wird bei Abruf gerendert, wenn nicht vorhanden; Rankings rendern per Job vor. Ungültig bei neuem
Asset-Paket (Paket-Hash im Schlüssel).

**Umgesetzt (Stufe 1, 2026-11-26):**
- `midgardcp assets render-resources --client <Client> --out <Ordner>` schreibt, was zrenderer liest (dessen
  `RESOURCES.md`): Sprites aus `인간족`, `도람족`, `방패`, `로브`, `악세사리`, `palette`, `imf`, `shadow.*` und 27 Lua-
  Tabellen (roh, zrenderer führt kompiliertes Lua selbst aus) – über den eigenen Client-Leser, ohne zextractor.
  **Gemessen** (Referenz-Client): 139 092 Dateien, 4,0 GiB in 53 s (Debug); davon Umhänge 3,0 GiB
  (jeder Umhang hat Sprites je Job), Köpfe/Körper 536 MiB, Kopfbedeckungen 456 MiB, Paletten 184 MiB.
- `[preview] zrenderer_url` + `token_env`/`token_file`; Compose-Dienst `zrenderer` (Profil `preview`,
  `docker/zrenderer/zrenderer.conf`). Look aus `char` (`class`, `sex`, `hair`, `hair_color`, `clothes_color`, `body`,
  `weapon`, `shield`, `head_top/mid/bottom`, `robe`) → `POST /render?downloadimage` (stehend, Blick zum Betrachter,
  Bild 0, Leinwand 150 × 180 mit den Füßen bei 75/150, Schatten); Farbe 0 = Standardpalette.
- **Drehen und Haltung:** `?dir=0–7&pose=stand|walk|sit` an allen Bild-Routen (auch Umkleide). RO-Sprites sind 2D mit
  acht Blickrichtungen (0 vorn, 1 vorn links, 2 links … 4 hinten … 6 rechts, 7 vorn rechts); die ACT-Aktion ist
  Grundaktion × 8 + Richtung (0–7 Stehen, 8–15 Gehen, 16–23 Sitzen). Stehen/Sitzen: ein Bild, Kopf gerade; Gehen:
  `frame = -1`, zrenderer liefert ein animiertes PNG (APNG). Ein stufenloses 360° gibt es im Spiel nicht – die acht
  Richtungen sind genau das, was der Client zeigt. Im Frontend: Figur ziehen (Maus/Finger, ≈ 28 px je Richtung, folgt
  dem Griffpunkt), Pfeiltasten, Dreh-Knöpfe; die Nachbarrichtungen werden vorgeladen, beim Drehen bleibt das alte Bild
  bis das neue da ist (kein Aufblitzen).
- Cache `<data_dir>/assets/look/<blake2s(Anfrage + Manifest-Version)>.png`: ein neuer Client-Import zeichnet neu; jede
  Richtung/Haltung ist eine eigene Datei (höchstens 24 je Look).
  Antwort nur, wenn sie ein PNG unter 2 MiB ist; Zeitlimit 15 s.
- Routen: Besitzer `/me/realms/{r}/characters/{id}/look` (`private`), öffentliches Profil
  `/realms/{r}/profiles/{name}/look` (nur wenn öffentlich; 5 min Cache). `/site` meldet `character_pictures`, damit das
  Frontend ohne Renderer keine Bilder anfragt.
- **Gemessen** mit `zhade/zrenderer:latest` (amd64, auf Apple Silicon emuliert) und dem Dev-Client: erstes Bild 92 ms,
  aus dem Cache 4,6 ms; Assassin Cross mit Flügeln, Blumenschmuck und Haarfarbe korrekt. Fehlende Waffen-Leuchtsprites
  des Clients (`*_검광.act`) meldet zrenderer nur im Log.

## 6. Karten

- Minimap aus `data/texture/유저인터페이스/map/{map}.bmp` → WebP.
- Ohne Client: Kartenbild aus GAT berechnen (`rgrf-formats::gat::Gat::to_image`, begehbar/Wasser/Wand) – braucht GAT aus
  GRF oder Server-`mapcache` **[Vorschlag; Server-mapcache-Format prüfen]**.
- Spawn-Punkte aus `npc/`-Scripts (`monster`-Zeilen) → Overlay auf der Minimap (M4, optional).
