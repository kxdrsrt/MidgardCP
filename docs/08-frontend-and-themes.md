# 08 – Frontend, UI/UX und Theme-Engine

## 1. Stack [Entscheidung, Versionen in M0 prüfen]

React 19 · Vite · TypeScript (strict) · Tailwind CSS v4 (CSS-first `@theme`) · shadcn/ui · TanStack Router
(dateibasiert, typisierte Params/Search) · TanStack Query (Server-State) · react-hook-form + zod · i18next · lucide-react ·
Paketmanager pnpm. Kein globaler Store außer einem kleinen Kontext für Session und aktuellen Realm.

Typisierter API-Client: `openapi.json` (aus `utoipa`) → `openapi-typescript` → `openapi-fetch`. CI prüft, dass der
generierte Client aktuell ist.

## 2. Informationsarchitektur

```
/                         Dashboard (umgesetzt): Hero mit Download-Button, News-Carousel, Status aller Realms, Community-Links, Schnellzugriff
                          Header: Navigation (Dashboard, Rankings & WoE, Online, Markt, Datenbank), Download-Button und je Realm ein Chip
                          (Kurzname, drei Punkte Login/Char/Map, Spielerzahl; Klick wählt den Realm). Realm = Browserwahl, sonst Standard-Realm
                          des Kontos, sonst der erste. `/rankings?kind=woe` ersetzt `/castles` (Weiterleitung).
/r/:realm/                Realm-Startseite
/r/:realm/rankings/:kind  Rankings (base, job, zeny, guild, mvp, class/:job, custom/:id)
/r/:realm/db/items[/:id]  Item-DB      /r/:realm/db/mobs[/:id]  Monster-DB   /r/:realm/db/maps[/:map]
/r/:realm/market          Händlersuche   /r/:realm/woe  Burgen
/r/:realm/c/:charName     Öffentliches Charakterprofil (wenn freigegeben)
/news, /news/:slug, /p/:slug, /downloads, /changelog
/login, /register, /verify, /reset, /setup (nur First-Boot), /launcher (Patcher)
/me                       Konto: Übersicht, Sicherheit (Passwort, 2FA, Sitzungen), Discord, Datenexport
/me/accounts              Spielkonten je Realm
/me/characters            Charaktere je Realm, Selbsthilfe
/me/inbox                 Web-Inbox (Escrow)
/me/attendance /me/vote /me/shop /me/tickets   (je nach Feature-Flag; /me/attendance umgesetzt, Menüpunkt „Täglich“)
/admin/...                Dashboard, Konten, Realms, Logs, CMS, Tickets, Shop, Assets, Theme, Module (/admin/modules: Schalter + Kalender), API-Keys, Audit
```

Realm-Switcher in der Kopfzeile ersetzt `:realm` in der aktuellen Route (wenn die Seite realm-gebunden ist).

## 3. Theme-Engine

**Token-Schema** (CSS-Variablen, in `:root` und `.dark`; Tailwind v4 `@theme inline` mappt sie auf Utilities):

| Gruppe | Tokens |
|---|---|
| Flächen | `--bg-canvas`, `--bg-surface`, `--bg-surface-raised`, `--bg-overlay` |
| Text | `--text-primary`, `--text-secondary`, `--text-muted`, `--text-on-accent` |
| Akzent | `--accent-primary`, `--accent-primary-hover`, `--accent-secondary` |
| Status | `--success`, `--warning`, `--danger`, `--info` |
| Linien | `--border-subtle`, `--border-strong`, `--ring` |
| Form | `--radius`, `--radius-sm`, `--radius-lg`, `--shadow-elevation` |
| Schrift | `--font-heading`, `--font-body`, `--font-mono` |
| RO-spezifisch | `--item-rarity-*` (optional), `--rank-gold/silver/bronze` |

shadcn-Variablen (`--background`, `--foreground`, `--primary` …) werden auf diese Tokens gemappt, damit shadcn-Komponenten
unverändert funktionieren.

- **Admin-Editor:** Farbwähler mit Kontrastprüfung (WCAG AA, Warnung unter 4.5:1), Live-Vorschau, Logo/Banner/Favicon
  hochladen, Schriften aus einer Liste selbst gehosteter Fonts (keine Google-Fonts-Hotlinks), Export/Import als JSON.
- **Presets:** `themes/*.json` (Tokens + Metadaten); im Image enthalten, eigene per Volume `/data/themes`.
- **Auslieferung:** aktives Theme als `/theme.css` (vom Server erzeugt, ETag); kein Flackern: Inline-Script setzt
  `.dark` vor dem ersten Paint nach `prefers-color-scheme`/Nutzerwahl.
- Keine beliebigen CSS-/JS-Uploads (Sicherheit). Für tiefere Anpassungen: Fork/Build mit eigenem Theme-Paket.

**Umgesetzt (2026-11-26):**
- Presets `themes/midgard.json` (= `tokens.css`) und `themes/ember.json` sind im Binary; eigene als JSON unter
  `<data_dir>/themes/` (ungültige oder doppelte ids werden mit Warnung übersprungen). Format: `id`, `name`,
  `description`, `radius`, `font_heading`, `font_body`, `dark` und `light` (alle 22 Farb-Tokens).
- Aktives Theme in `site_setting` (Schlüssel `theme`): Preset plus Overrides je Darstellung, Radius, Schriften, Logo,
  Überschriften-Schrift. `/theme.css` erzeugt der Server bei jedem Aufruf (ETag, `no-cache`); Selektoren
  `:root:root`/`:root.dark`/`:root.light` schlagen `tokens.css` über die Spezifität, nicht über die Reihenfolge. Jeder
  Wert wird zeichenweise geprüft – auch aus Datenbank und Preset-Dateien –, nur `#rrggbb`, `oklch(L C H [/ A])`, Radius
  0–2 rem bzw. 0–32 px und Schriften aus einer festen Liste lokaler Font-Stacks (`system`, `rounded`, `serif`,
  `condensed`, `mono`); ein ungültiger Override fällt auf den Preset-Wert zurück.
- Staff-Seite `/admin/theme` (`site.manage`): Preset-Karten, Farbwähler je Token und Darstellung (Zurücksetzen je Token),
  Vorschau hell und dunkel nebeneinander (`.theme-scope` rechnet die shadcn-Farben im Teilbaum neu; die `dark:`-Variante
  endet an einem verschachtelten `.light`), WCAG-Prüfung von 11 Paaren (Text 4,5:1, Eingabe-Ränder 3:1) mit Warnung,
  Eckenradius, Schriften, Export/Import als Preset-JSON. Speichern lädt `/theme.css` sofort neu.
- Logo (PNG/JPEG/WebP/GIF → PNG ≤ 512 × 512) für Kopfzeile und Browser-Tab; Überschriften-Schrift als WOFF2 (≤ 2 MiB,
  per `@font-face` selbst gehostet, keine Font-Hotlinks). Audit `site.theme_saved`, `site.logo_*`, `site.font_*`.
- **Gemessen:** Die Kontrastrechnung (OKLCH → sRGB, WCAG) trifft die früheren Messungen am gerenderten Midgard-Theme
  (9,41 / 5,68 / 4,78 / 3,54 / 3,64); Ember („Glut“) besteht alle Paare in beiden Darstellungen (dunkel u. a. Text
  15,8, gedämpft 6,3, Akzent-Text 8,0, Ränder 3,7; hell gedämpft 6,1, Text auf Akzent 5,0, Ränder 3,7). Vitest prüft
  beide Presets bei jedem Lauf.

## 4. Default-Theme „Midgard“

Hell und Dunkel gleichwertig; **Standard folgt dem System** (Darstellung „Automatisch“, im Menü überschreibbar).
Geändert 2026-11-26 nach Apple-HIG (`dark-mode.md`: eine eigene App-Einstellung, die das System ignoriert, wirkt
„kaputt“); wer abends spielt, hat meist ohnehin den Dunkelmodus im System. Ruhige Flächen, ein warmer Akzent, klare
Tabellen. Item-Icons in 24/48 px (nur ganzzahlig skaliert, `image-rendering: pixelated`).

**Design-Pass nach Apple HIG (2026-11-26)**, gemessen statt geschätzt:
- Kontrast (WCAG, auf `--bg-surface`): Bernstein als Text war im Hellmodus 2,37:1 → eigenes Token `--accent-ink`
  (hell 5,68:1, dunkel = Akzent 9,41:1); Warnung 3,31 → 4,78, Gold/Silber/Bronze im Hellmodus eigene Werte
  (4,89 / 5,51 / 5,27); Eingabe-Ränder `--border-strong` 1,74 → 3,64 (hell) bzw. 1,95 → 3,54 (dunkel).
- Bedienelemente auf Touch-Geräten mindestens 44 × 44 px (`pointer: coarse`), am Desktop kompakt.
- Druckzustand (`:active` skaliert auf 0,97, sofort), bei „Bewegung reduzieren“ ohne Skalierung.
- Kopfzeile als durchscheinendes Material mit Unschärfe; die Kante erscheint erst, wenn Inhalt darunter liegt
  (Scroll-Kante statt fester Linie). „Transparenz reduzieren“ → deckend, „Kontrast erhöhen“ → deckend mit
  kräftiger Kante, Nebentext und Linien eine Stufe kräftiger.
- Aktueller Menüpunkt: Gewicht + Akzentbalken, nicht nur Farbe. Seitliche Listen (Navigation, Segmente) blenden
  nur an der Seite aus, auf der es weitergeht.
- Buttons: Verb als Beschriftung plus bekanntes Symbol aus einem Satz (Lucide, gleiche Strichstärke wie der Text,
  `aria-hidden`), z. B. Speichern, Löschen (Papierkorb), Sperren (Schloss), Bannen, Anmelden. „Abbrechen“ und
  Textlinks bleiben ohne Symbol (HIG `buttons.md`: bekannte Aktionen mit bekannten Symbolen, sonst Text).
- Segmentierte Steuerung (`<Segmented>`) für Rankings und Online statt loser Knöpfe; Pfeiltasten, Home/End.
- Ladezustände als Platzhalterzeilen in Form des Inhalts, erst nach 150 ms sichtbar (kein Flackern).
- Überschriften mit negativer Laufweite (−0,022 em) und engem Zeilenabstand, Tabellen mit Tabellenziffern.
- Signatur: echte Item-Grafik aus dem Client in ruhiger, zurückhaltender Oberfläche; der Akzent bleibt für
  Hauptaktionen, Auswahl und Veredelungsstufen.

**Startseite (umgesetzt):** Hero mit Banner des Betreibers und zwei Verläufen (von unten und von der Textseite),
damit Schrift auf jedem Motiv lesbar bleibt; ohne Banner eine ruhige Fläche. Danach Highlights, Realms mit Raten und
Live-Spielerzahl, News, „Über“. Ein Betreiber kann MidgardCP damit direkt als Website unter der Hauptdomain
betreiben (statt `cp.`-Subdomain).

**Presets im Repo:** `midgard` (neutral, Standard) und `ember` („Glut“: warme Kohle-Flächen, Feuer-Orange, Gold für
Ränge, Überschriften in **Cinzel** wie im OpenThor-Patcher; das Logo lädt der Inhaber unter Verwaltung → Theme hoch, das
Repo enthält kein Markenmaterial). Cinzel (SIL OFL 1.1) liegt als WOFF2 (47 KB) in `frontend/public/fonts/`, ist
statisch per `@font-face` deklariert und wird nur geladen, wenn ein Theme sie nutzt. Jede Schrift bringt ihre
Überschriften-Laufweite mit (`--heading-tracking`, Cinzel +0,04 em, sonst 0), weil die Kapitälchen-Schrift mit der
sonst üblichen negativen Laufweite zu eng wird. Ein Preset ist nur Tokens + Asset-Verweise; es zeigt anderen Betreibern, wie ein eigenes Theme
aussieht.

## 5. UX-Regeln

- Mobile zuerst für Spielerseiten (Rankings, Inbox, Vote laufen oft am Handy), Admin primär Desktop.
- Jede Liste: Suche, Filter, Sortierung, Pagination in der URL (teilbare Links).
- Leere und Fehlerzustände ausformuliert („Realm HR ist gerade nicht erreichbar – Daten von 21:05“).
- Optimistische UI nur, wo rückgängig machbar; Zustellungen zeigen echten Fortschritt.
- Item-Tooltips wie im Spiel (Name, Slots, Beschreibung mit Farbcodes, Karten), per Tastatur erreichbar.
- Barrierefreiheit: Radix-Primitives (shadcn), Fokus sichtbar, `prefers-reduced-motion`, `prefers-reduced-transparency`
  und `prefers-contrast` respektiert, Touch-Ziele ≥ 44 px, Text ≥ 4,5:1 in beiden Darstellungen.
- Performance-Budget: Startseite < 150 KB JS (gzip), Route-Splitting, LCP < 2 s auf 4G **[Ziel, messen mit Lighthouse]**.

## 6. Sprache

Deutsch und Englisch zum Start, weitere Sprachen später. Oberfläche: `frontend/src/i18n/{de,en}.json`, Englisch ist
die Referenz und der Rückfall. `src/i18n/locales.test.ts` prüft jede Sprachdatei gegen `en.json`: gleiche Schlüssel
(Pluralformen `_one`/`_few`/… je Sprache) und gleiche `{{Platzhalter}}`. Mails: `crates/midgard-server/src/mail.rs`,
Sprache aus `account.locale` (unbekannt → Englisch). Item-/Mob-Namen kommen aus den Spieldaten (Sprache des Clients).

Neue Sprache: `xx.json` neben `en.json` anlegen (der Test findet sie von selbst), in `src/i18n/index.ts` unter
`resources` eintragen, in der Sprachauswahl (`routes/__root.tsx`) mit ihrem eigenen Namen ergänzen; für Mails in der
Sprache `api::locale` und die Vorlagen in `mail.rs` erweitern.
