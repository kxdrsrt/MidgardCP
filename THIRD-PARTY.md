# Third-party components

Dependencies are checked with `cargo deny check` (`deny.toml`). Licences allowed without exception: MIT, Apache-2.0
(also with LLVM exception), BSD-2/3-Clause, 0BSD (e.g. `quoted_printable` via lettre), ISC, Unicode-3.0, Zlib, CC0-1.0.

| Component | Licence | Why it is allowed |
|---|---|---|
| `webpki-roots` (via sqlx/rustls) | CDLA-Permissive-2.0 | Mozilla's CA certificate list, a permissive data licence; only for this crate |
| `webpki-root-certs` (via reqwest) | CDLA-Permissive-2.0 | The same Mozilla CA list as certificates; only for this crate |
| Cinzel font (`frontend/public/fonts/cinzel.woff2`, © The Cinzel Project Authors) | SIL OFL 1.1 | Bundled unchanged except for WOFF2 packing (fontTools); licence next to it in `Cinzel-OFL.txt`; heading font of the `ember` theme, as in OpenThorPatcher |
| `rgrf-core`, `rgrf-formats` (RustyGRF, git) | MIT OR Apache-2.0 | Same author; reads client archives, renders sprites, decompiles Lua |

Own artwork: the donation package pictures (`frontend/public/donate/*.webp`) were made for MidgardCP and are under the
project licence.

The PayPal mark on the PayPal button (`frontend/src/components/donations/paypal-mark.tsx`) is the simple-icons path
(CC0-1.0); PayPal and its logo are trademarks of PayPal, used only to name the payment method
(https://newsroom.paypal-corp.com/media-resources).

The social network marks on the dashboard and in the footer (`frontend/src/components/social-icon.tsx`: Discord, YouTube,
Facebook, Instagram, TikTok, X, Twitch, GitHub) are the simple-icons paths (CC0-1.0); the names and logos are trademarks of
their owners, used only to point to the matching link.

The icons in the footer of the mails (`frontend/public/mail/*.png`) are rendered from the simple-icons paths for Discord and
GitHub (CC0-1.0) and the Lucide icons `messages-square` and `layout-dashboard` (ISC); the names and logos are trademarks of
their owners, used only to point to the matching link.

Not part of MidgardCP, run beside it (optional): the zrenderer image (`zhade/zrenderer`, MIT, by zhad3) draws character
pictures; nothing of it is copied into this repository.

Not part of MidgardCP: rAthena (GPL-3.0) SQL files and YAML databases are read at run time or mounted in the
development compose file, never copied into this repository.
