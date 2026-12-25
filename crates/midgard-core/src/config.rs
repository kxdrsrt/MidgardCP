//! Configuration: defaults, then a TOML file, then environment variables `MIDGARD__SECTION__KEY`.
//!
//! Secrets are never required inside the file: every password can come from an environment variable
//! (`password_env`) or a file (`password_file`, Docker secrets).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use figment::Figment;
use figment::providers::{Env, Format, Serialized, Toml};
use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("configuration: {0}")]
    Load(#[from] Box<figment::Error>),
    #[error("configuration: {0}")]
    Invalid(String),
    #[error("configuration: cannot read secret file {path}: {source}")]
    SecretFile {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("configuration: environment variable {0} is not set")]
    SecretEnv(String),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub database: DatabaseConfig,
    #[serde(default, rename = "realm")]
    pub realms: Vec<RealmConfig>,
    #[serde(default)]
    pub security: SecurityConfig,
    #[serde(default)]
    pub mail: MailConfig,
    #[serde(default)]
    pub public: PublicConfig,
    #[serde(default)]
    pub assets: AssetsConfig,
    #[serde(default)]
    pub preview: PreviewConfig,
    #[serde(default)]
    pub features: FeaturesConfig,
    #[serde(default)]
    pub oauth: OAuthConfig,
    #[serde(default)]
    pub sso: SsoConfig,
    #[serde(default)]
    pub donations: DonationsConfig,
}

/// Payment providers for the `donations` module (packages and texts under Staff → Donations). A provider is on when
/// its table is set.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DonationsConfig {
    pub stripe: Option<StripeConfig>,
    pub paypal: Option<PayPalConfig>,
    pub btcpay: Option<BtcPayConfig>,
    pub nowpayments: Option<NowPaymentsConfig>,
    /// Discord roles for donors (tiers under Staff → Donations).
    pub discord: Option<DonorDiscordConfig>,
}

/// A bot in your Discord server gives donors their role. Needs the "Manage Roles" permission, and its own role must
/// sit above the donor roles (Discord only lets a bot grant roles below its highest one). Donors link Discord under
/// Account → Sign-in.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DonorDiscordConfig {
    /// The server id (digits).
    #[serde(deserialize_with = "ids::string")]
    pub guild_id: String,
    pub bot_token_env: Option<String>,
    pub bot_token_file: Option<PathBuf>,
    /// Tests only: a stand-in for `https://discord.com/api/v10`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[doc(hidden)]
    pub endpoint_base: Option<String>,
}

impl DonorDiscordConfig {
    pub fn bot_token(&self) -> SecretSource {
        SecretSource {
            password_env: self.bot_token_env.clone(),
            password_file: self.bot_token_file.clone(),
        }
    }
}

/// A self-hosted BTCPay Server (Greenfield API, works with 1.x and 2.x). In the store: an API key with
/// `btcpay.store.cancreateinvoice` and `btcpay.store.canviewinvoices`, and a webhook to `<public_url>/hooks/btcpay`
/// (all invoice events are fine; MidgardCP reads the invoice from the API before booking).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BtcPayConfig {
    /// The server's address, e.g. `https://pay.example.org`.
    pub url: String,
    #[serde(deserialize_with = "ids::string")]
    pub store_id: String,
    pub api_key_env: Option<String>,
    pub api_key_file: Option<PathBuf>,
    /// The webhook's secret (shown when the webhook is created).
    pub webhook_secret_env: Option<String>,
    pub webhook_secret_file: Option<PathBuf>,
}

impl BtcPayConfig {
    pub fn api_key(&self) -> SecretSource {
        SecretSource {
            password_env: self.api_key_env.clone(),
            password_file: self.api_key_file.clone(),
        }
    }
    pub fn webhook_secret(&self) -> SecretSource {
        SecretSource {
            password_env: self.webhook_secret_env.clone(),
            password_file: self.webhook_secret_file.clone(),
        }
    }
}

/// NOWPayments (hosted crypto checkout). The API key and the IPN secret key come from the dashboard (Payment
/// Settings); MidgardCP sends `<public_url>/hooks/nowpayments` as callback address with every invoice.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NowPaymentsConfig {
    pub api_key_env: Option<String>,
    pub api_key_file: Option<PathBuf>,
    pub ipn_secret_env: Option<String>,
    pub ipn_secret_file: Option<PathBuf>,
    /// `true`: `api-sandbox.nowpayments.io` (test coins, no real money).
    #[serde(default)]
    pub sandbox: bool,
    /// Tests only: a stand-in for NOWPayments' API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[doc(hidden)]
    pub endpoint_base: Option<String>,
}

impl NowPaymentsConfig {
    pub fn api_key(&self) -> SecretSource {
        SecretSource {
            password_env: self.api_key_env.clone(),
            password_file: self.api_key_file.clone(),
        }
    }
    pub fn ipn_secret(&self) -> SecretSource {
        SecretSource {
            password_env: self.ipn_secret_env.clone(),
            password_file: self.ipn_secret_file.clone(),
        }
    }
}

/// PayPal Checkout (Orders v2). Webhook to add under the REST app: `<public_url>/hooks/paypal` with the events
/// `CHECKOUT.ORDER.APPROVED`, `PAYMENT.CAPTURE.COMPLETED`, `PAYMENT.CAPTURE.DENIED`, `PAYMENT.CAPTURE.REFUNDED`,
/// `PAYMENT.CAPTURE.REVERSED`, `CUSTOMER.DISPUTE.CREATED`, `CUSTOMER.DISPUTE.UPDATED`, `CUSTOMER.DISPUTE.RESOLVED`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayPalConfig {
    #[serde(deserialize_with = "ids::string")]
    pub client_id: String,
    pub client_secret_env: Option<String>,
    pub client_secret_file: Option<PathBuf>,
    /// The id PayPal shows for the webhook (needed to verify deliveries).
    #[serde(deserialize_with = "ids::string")]
    pub webhook_id: String,
    /// `true`: `api-m.sandbox.paypal.com` (test accounts, no real money).
    #[serde(default)]
    pub sandbox: bool,
    /// Tests only: a stand-in for PayPal's API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[doc(hidden)]
    pub endpoint_base: Option<String>,
}

impl PayPalConfig {
    pub fn secret(&self) -> SecretSource {
        SecretSource {
            password_env: self.client_secret_env.clone(),
            password_file: self.client_secret_file.clone(),
        }
    }
}

/// Stripe Checkout. Webhook endpoint to add in the Stripe dashboard: `<public_url>/hooks/stripe` with the events
/// `checkout.session.completed`, `checkout.session.async_payment_succeeded`, `checkout.session.async_payment_failed`,
/// `checkout.session.expired`, `charge.refunded`, `charge.dispute.created`, `charge.dispute.updated`,
/// `charge.dispute.closed`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StripeConfig {
    /// Secret key (`sk_live_…`/`sk_test_…`) or a restricted key with write access to Checkout Sessions and read
    /// access to charges and disputes.
    pub secret_key_env: Option<String>,
    pub secret_key_file: Option<PathBuf>,
    /// The webhook endpoint's signing secret (`whsec_…`).
    pub webhook_secret_env: Option<String>,
    pub webhook_secret_file: Option<PathBuf>,
    /// Tests only: a stand-in for `https://api.stripe.com`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[doc(hidden)]
    pub endpoint_base: Option<String>,
}

impl StripeConfig {
    pub fn secret_key(&self) -> SecretSource {
        SecretSource {
            password_env: self.secret_key_env.clone(),
            password_file: self.secret_key_file.clone(),
        }
    }

    pub fn webhook_secret(&self) -> SecretSource {
        SecretSource {
            password_env: self.webhook_secret_env.clone(),
            password_file: self.webhook_secret_file.clone(),
        }
    }
}

/// Sign-in and sign-up with other accounts (docs/04-security.md §2). A provider is on when its table is set. The
/// redirect URL to register at the provider is `<public_url>/oauth/<provider>/callback`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OAuthConfig {
    /// A provider sign-in whose address the provider has confirmed signs in to the existing web account with that
    /// (confirmed) address, and links the identity to it. Off by default: identities are then found only by provider
    /// and subject, and an address that has an account already asks to sign in there first and link under Security.
    #[serde(default)]
    pub link_verified_email: bool,
    pub discord: Option<DiscordOAuth>,
    pub google: Option<OAuthClient>,
    pub apple: Option<AppleOAuth>,
    pub steam: Option<SteamOAuth>,
}

/// Other sites of yours (a forum, a wiki) that let people sign in with their MidgardCP account: MidgardCP then
/// acts as the OAuth 2.0 provider (`/sso/authorize`, `/sso/token`, `/sso/userinfo`; authorization code flow, PKCE
/// supported). Each client is a first-party site with its own secret and exact redirect URIs.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SsoConfig {
    #[serde(default, rename = "client")]
    pub clients: Vec<SsoClient>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SsoClient {
    /// Lowercase letters, digits, `-` and `_` (the `client_id` the site sends).
    pub id: String,
    /// Shown nowhere yet; for the operator's own overview.
    #[serde(default)]
    pub name: Option<String>,
    /// Exact `redirect_uri` values the site may use (https, or http on localhost for tests).
    pub redirect_uris: Vec<String>,
    /// Where `/sso/signup?client=<id>` leads after the person has registered and signed in: the page of the site that
    /// starts its sign-in again (for Flarum `https://board.example.org/auth/generic`). Without it that route is off.
    #[serde(default)]
    pub start_url: Option<String>,
    pub secret_env: Option<String>,
    pub secret_file: Option<PathBuf>,
}

impl SsoClient {
    pub fn secret(&self) -> SecretSource {
        SecretSource {
            password_env: self.secret_env.clone(),
            password_file: self.secret_file.clone(),
        }
    }

    /// `true` for an exact match with one of the configured redirect URIs.
    pub fn allows_redirect(&self, uri: &str) -> bool {
        self.redirect_uris.iter().any(|u| u == uri)
    }
}

/// An OAuth 2.0 client: id in the config, secret from the environment or a file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OAuthClient {
    #[serde(deserialize_with = "ids::string")]
    pub client_id: String,
    pub client_secret_env: Option<String>,
    pub client_secret_file: Option<PathBuf>,
    /// Tests only: a stand-in for the provider (`http://127.0.0.1:…`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[doc(hidden)]
    pub endpoint_base: Option<String>,
}

impl OAuthClient {
    pub fn secret(&self) -> SecretSource {
        SecretSource {
            password_env: self.client_secret_env.clone(),
            password_file: self.client_secret_file.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscordOAuth {
    #[serde(deserialize_with = "ids::string")]
    pub client_id: String,
    pub client_secret_env: Option<String>,
    pub client_secret_file: Option<PathBuf>,
    /// Only members of this Discord server may sign up or sign in with Discord (server id, digits).
    #[serde(default, deserialize_with = "ids::opt_string")]
    pub guild_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[doc(hidden)]
    pub endpoint_base: Option<String>,
}

impl DiscordOAuth {
    pub fn client(&self) -> OAuthClient {
        OAuthClient {
            client_id: self.client_id.clone(),
            client_secret_env: self.client_secret_env.clone(),
            client_secret_file: self.client_secret_file.clone(),
            endpoint_base: self.endpoint_base.clone(),
        }
    }
}

/// Sign in with Apple: a Services ID, the team id and a private key (`.p8`) to sign the client secret.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppleOAuth {
    /// The Services ID (e.g. `com.example.web`).
    #[serde(deserialize_with = "ids::string")]
    pub client_id: String,
    #[serde(deserialize_with = "ids::string")]
    pub team_id: String,
    #[serde(deserialize_with = "ids::string")]
    pub key_id: String,
    pub private_key_file: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[doc(hidden)]
    pub endpoint_base: Option<String>,
}

/// Sign in through Steam (OpenID 2.0; Steam shares no e-mail address, so sign-up asks for one).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamOAuth {
    /// Optional Steam Web API key to read the persona name.
    pub api_key_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[doc(hidden)]
    pub endpoint_base: Option<String>,
}

/// Optional modules (docs/05-features.md). Off = no menu entry, no page, its endpoints answer 404. Staff with
/// `site.manage` can override each switch in the admin UI; this is the default until then.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeaturesConfig {
    /// Daily login reward (calendar under Staff → Modules). Item days need a realm with `delivery` = `rodex` or
    /// `claim` (courier NPC); without one the calendar pays points.
    #[serde(default)]
    pub attendance: bool,
    /// Vote for points: vote links per toplist, callbacks under `/hooks/vote/…` (Staff → Modules).
    #[serde(default)]
    pub vote: bool,
    /// Support tickets (Staff → Tickets, permission `tickets.manage`).
    #[serde(default)]
    pub tickets: bool,
    /// Discord webhooks for the staff channel (Staff → Modules).
    #[serde(default)]
    pub discord: bool,
    /// Season rankings with rewards (Staff → Seasons). Item rewards need a realm with `delivery` = `rodex` or `claim`.
    #[serde(default)]
    pub seasons: bool,
    /// Item shop for web currencies (Staff → Shop, permission `shop.manage`); policy `cosmetic` by default.
    #[serde(default)]
    pub shop: bool,
    /// Donations for credits (Staff → Donations, permission `donations.manage`); needs at least one provider
    /// (`[donations.stripe]`, `[donations.paypal]`, `[donations.btcpay]`, `[donations.nowpayments]`).
    #[serde(default)]
    pub donations: bool,
    /// A small page for game launchers (`/launcher?realm=…&lang=…`): status, online count, next WoE, news, links.
    /// OpenThorPatcher shows it as `news_url`.
    #[serde(default)]
    pub launcher: bool,
    /// Staff → Anti-Cheat for realms that run OdinGuard (its `og_*` tables in the realm database): flags, machines,
    /// related accounts, machine bans. Writes need `game.ban` and the realm's write user.
    #[serde(default)]
    pub odinguard: bool,
    /// Widgets for other websites (`/embed/status`, `/embed/news`, `/embed/rankings`) and CORS on the public JSON API;
    /// which sites: `public.embed_origins`.
    #[serde(default)]
    pub widgets: bool,
}

/// Character pictures (paperdoll) drawn by a zrenderer sidecar (docs/06-assets-and-rendering.md §5). Unset
/// `zrenderer_url`: no character pictures.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewConfig {
    /// e.g. `http://zrenderer:11011` (the compose service).
    #[serde(default)]
    pub zrenderer_url: Option<String>,
    /// Access token of the sidecar, from this environment variable or file.
    #[serde(default)]
    pub token_env: Option<String>,
    #[serde(default)]
    pub token_file: Option<PathBuf>,
}

impl PreviewConfig {
    pub fn token(&self) -> Result<Option<String>, ConfigError> {
        SecretSource {
            password_env: self.token_env.clone(),
            password_file: self.token_file.clone(),
        }
        .resolve()
    }
}

/// Client assets read straight from a client folder on the server (docs/06-assets-and-rendering.md §3).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetsConfig {
    /// Client folder with `DATA.INI` and its GRFs (read-only mount, e.g. `/data/client`). Unset: assets come from
    /// uploads only.
    #[serde(default)]
    pub client_dir: Option<PathBuf>,
    /// itemInfo files in priority order, relative to `client_dir` (e.g. `System/iteminfo_import.lua`,
    /// `System/itemInfo_kro.lub`). Empty: the only `System/iteminfo*` file.
    #[serde(default)]
    pub item_info: Vec<String>,
    /// Code page of item names and descriptions that are not UTF-8.
    #[serde(default)]
    pub encoding: Option<String>,
    /// Import again by itself when `DATA.INI`, an archive or an itemInfo file changes (checked every 10 minutes).
    #[serde(default)]
    pub auto_import: bool,
    /// Mirror of the client pictures in an S3-compatible bucket; browsers then load them from there.
    #[serde(default)]
    pub s3: Option<S3Config>,
}

/// An S3-compatible bucket (AWS S3, Cloudflare R2, MinIO) that mirrors the client pictures (docs/06 §2). The volume
/// stays the source: imports and uploads write there, MidgardCP copies the changes to the bucket.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct S3Config {
    /// `false` keeps the block but turns the mirror off (handy where the file is fixed, as in Easypanel).
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// API endpoint without the bucket, e.g. `https://<account>.r2.cloudflarestorage.com` or `http://minio:9000`
    /// (path-style requests). Unset or empty: AWS S3 (`https://<bucket>.s3.<region>.amazonaws.com`).
    #[serde(default)]
    pub endpoint: Option<String>,
    /// `auto` for R2; the bucket's region for AWS; MinIO: `us-east-1`.
    #[serde(default = "default_s3_region")]
    pub region: String,
    pub bucket: String,
    /// Folder inside the bucket, e.g. `midgard` (empty: the bucket root).
    #[serde(default)]
    pub prefix: String,
    pub access_key_id: String,
    #[serde(default)]
    pub secret_access_key_env: Option<String>,
    #[serde(default)]
    pub secret_access_key_file: Option<PathBuf>,
    /// Where browsers find `prefix`, without a trailing slash: e.g. `https://pub-….r2.dev/midgard` or
    /// `https://assets.example.org/midgard`.
    pub public_url: String,
}

impl S3Config {
    pub fn endpoint(&self) -> Option<&str> {
        self.endpoint.as_deref().filter(|e| !e.is_empty())
    }

    pub fn secret_access_key(&self) -> Result<Option<String>, ConfigError> {
        SecretSource {
            password_env: self.secret_access_key_env.clone(),
            password_file: self.secret_access_key_file.clone(),
        }
        .resolve()
    }

    /// `scheme://host[:port]` of `public_url` (for the content security policy).
    pub fn public_origin(&self) -> &str {
        let rest_at = self.public_url.find("://").map_or(0, |i| i + 3);
        let end = self.public_url[rest_at..]
            .find('/')
            .map_or(self.public_url.len(), |i| rest_at + i);
        &self.public_url[..end]
    }

    fn check(&self) -> Result<(), String> {
        let path_ok = |p: &str| {
            p.split('/').all(|seg| {
                !seg.is_empty()
                    && seg != "."
                    && seg != ".."
                    && seg
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            })
        };
        if self.endpoint().is_some_and(|e| !origin_ok(e)) {
            return Err(
                "endpoint must be an origin like https://<account>.r2.cloudflarestorage.com".into(),
            );
        }
        if !(3..=63).contains(&self.bucket.len())
            || !self
                .bucket
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'))
        {
            return Err(format!("bucket {:?} is not a bucket name", self.bucket));
        }
        if self.region.is_empty()
            || !self
                .region
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(format!("region {:?} is not a region", self.region));
        }
        if !self.prefix.is_empty() && !path_ok(&self.prefix) {
            return Err(format!(
                "prefix {:?}: folder names without a leading or trailing slash",
                self.prefix
            ));
        }
        if self.access_key_id.is_empty()
            || !self
                .access_key_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric())
        {
            return Err("access_key_id is missing or not a key id".into());
        }
        if self.secret_access_key_env.is_none() && self.secret_access_key_file.is_none() {
            return Err("secret_access_key_env or secret_access_key_file is required".into());
        }
        let origin = self.public_origin();
        let path = &self.public_url[origin.len()..];
        if !origin_ok(origin) || !(path.is_empty() || path.strip_prefix('/').is_some_and(path_ok)) {
            return Err(format!(
                "public_url {:?} must look like https://assets.example.org/folder (no trailing slash, no query)",
                self.public_url
            ));
        }
        Ok(())
    }
}

fn default_s3_region() -> String {
    "us-east-1".into()
}

/// Public pages: server status, who is online, rankings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicConfig {
    /// Entries per ranking (1–1000).
    #[serde(default = "default_ranking_top")]
    pub ranking_top: u32,
    /// Rankings are computed at most this often; pages read the cached result.
    #[serde(default = "default_ranking_minutes")]
    pub ranking_refresh_minutes: u32,
    #[serde(default = "default_true")]
    pub zeny_ranking: bool,
    /// Permanent character variables written by `companion/npc/midgardcp_pvp.txt` (case-sensitive).
    #[serde(default = "default_pvp_kills")]
    pub pvp_kills_var: String,
    #[serde(default = "default_pvp_deaths")]
    pub pvp_deaths_var: String,
    /// How often the login/char/map ports and the online count are checked.
    #[serde(default = "default_status_seconds")]
    pub status_interval_seconds: u32,
    #[serde(default = "default_true")]
    pub who_is_online: bool,
    /// More pages that may show `/launcher` in a frame (`https://launcher.example.org`), besides this site and the
    /// OpenThorPatcher window (`tauri://localhost`, `http(s)://tauri.localhost`).
    #[serde(default)]
    pub launcher_frame_ancestors: Vec<String>,
    /// Module `widgets`: sites that may embed the widgets (`/embed/…` in a frame) and read the public JSON API from the
    /// browser (CORS, without cookies), e.g. `["https://example.org"]`. Empty = every site (it is all public data).
    #[serde(default)]
    pub embed_origins: Vec<String>,
    /// Item and monster database pages (and the matching MCP tools without a key).
    #[serde(default = "default_true")]
    pub database: bool,
    /// Search over the open vending shops and buying stores.
    #[serde(default = "default_true")]
    pub market: bool,
    /// Visitor statistics with a self-hosted Umami: path of its script on this site (`/_u/script.js`, routed to Umami
    /// by the reverse proxy). Only a path of this site, the policy allows no scripts from elsewhere.
    #[serde(default)]
    pub umami_script: Option<String>,
    /// The website id from Umami; both settings are needed, otherwise the pages carry no counter.
    #[serde(default)]
    pub umami_website_id: Option<String>,
}

/// A script path of this site: one leading slash and nothing that could leave the attribute or the origin.
pub fn own_script_path_ok(p: &str) -> bool {
    p.starts_with('/')
        && !p.starts_with("//")
        && p.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-'))
}

/// `https://host[:port]` or `http://…` in lower case, nothing after the authority.
pub fn origin_ok(o: &str) -> bool {
    let Some((scheme, rest)) = o.split_once("://") else {
        return false;
    };
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (rest, None),
    };
    matches!(scheme, "http" | "https")
        && !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        && port
            .is_none_or(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()))
}

fn default_ranking_top() -> u32 {
    100
}
fn default_ranking_minutes() -> u32 {
    5
}
fn default_pvp_kills() -> String {
    "PvPKills".into()
}
fn default_pvp_deaths() -> String {
    "PvPDeaths".into()
}
fn default_status_seconds() -> u32 {
    30
}

impl Default for PublicConfig {
    fn default() -> Self {
        Self {
            ranking_top: default_ranking_top(),
            ranking_refresh_minutes: default_ranking_minutes(),
            zeny_ranking: true,
            pvp_kills_var: default_pvp_kills(),
            pvp_deaths_var: default_pvp_deaths(),
            status_interval_seconds: default_status_seconds(),
            who_is_online: true,
            launcher_frame_ancestors: Vec::new(),
            embed_origins: Vec::new(),
            database: true,
            market: true,
            umami_script: None,
            umami_website_id: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecurityConfig {
    /// 32 bytes, base64 (`openssl rand -base64 32`). Prefer `secret_key_env`/`secret_key_file`.
    #[serde(default)]
    pub secret_key: Option<String>,
    #[serde(default)]
    pub secret_key_env: Option<String>,
    #[serde(default)]
    pub secret_key_file: Option<PathBuf>,
    /// Absolute session lifetime and idle timeout.
    #[serde(default = "default_session_days")]
    pub session_days: u32,
    #[serde(default = "default_idle_days")]
    pub idle_days: u32,
    /// Reverse proxies whose `X-Forwarded-For` is trusted: addresses or networks, e.g. `["10.0.0.0/8"]` for Traefik in
    /// Easypanel (Docker Swarm gives it no fixed address). Without it every visitor has the proxy's address and
    /// shares its rate limits.
    #[serde(default)]
    pub trusted_proxies: Vec<String>,
    #[serde(default = "default_true")]
    pub open_registration: bool,
    /// Sign-in with a 6-digit code sent by e-mail instead of the password (the second factor stays required).
    #[serde(default = "default_true")]
    pub login_by_email_code: bool,
    #[serde(default = "default_true")]
    pub require_2fa_for_admins: bool,
    /// Game accounts per master account and realm (the first one is made at sign-up). The first three get the ids of
    /// the master account's block ([`crate::ids`]); more would get ordinary ids.
    #[serde(default = "default_max_game_accounts")]
    pub max_game_accounts_per_realm: u32,
    /// The first game account id handed out in a realm: rAthena's `start_account_id`, 2000000 by default.
    #[serde(default = "default_game_account_id_base")]
    pub game_account_id_base: u32,
    /// Refuse sign-ups (and address changes) with an address from a throw-away mail service (mail.tm, 10minutemail,
    /// …; built-in list of about 10 000 domains).
    #[serde(default = "default_true")]
    pub block_disposable_email: bool,
    /// Domains (and their subdomains) that are refused as well, e.g. `["spam.example"]`.
    #[serde(default)]
    pub email_domain_block: Vec<String>,
    /// Domains that are accepted although the built-in list or `email_domain_block` has them.
    #[serde(default)]
    pub email_domain_allow: Vec<String>,
    /// A sign-up whose e-mail address is still unconfirmed after this many days is deleted (its user name and
    /// address are free again). 0 keeps them for ever.
    #[serde(default = "default_unverified_days")]
    pub unverified_account_days: u32,
}

fn default_unverified_days() -> u32 {
    7
}
fn default_session_days() -> u32 {
    30
}
fn default_idle_days() -> u32 {
    7
}
fn default_max_game_accounts() -> u32 {
    3
}

fn default_game_account_id_base() -> u32 {
    2_000_000
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self {
            secret_key: None,
            secret_key_env: None,
            secret_key_file: None,
            session_days: default_session_days(),
            idle_days: default_idle_days(),
            trusted_proxies: Vec::new(),
            open_registration: true,
            login_by_email_code: true,
            require_2fa_for_admins: true,
            max_game_accounts_per_realm: default_max_game_accounts(),
            game_account_id_base: default_game_account_id_base(),
            block_disposable_email: true,
            email_domain_block: Vec::new(),
            email_domain_allow: Vec::new(),
            unverified_account_days: default_unverified_days(),
        }
    }
}

impl SecurityConfig {
    pub fn secret_key(&self) -> Result<crate::secret::SecretKey, ConfigError> {
        let raw = match (
            &self.secret_key,
            &self.secret_key_env,
            &self.secret_key_file,
        ) {
            (Some(k), _, _) => k.clone(),
            (None, Some(_), _) | (None, None, Some(_)) => SecretSource {
                password_env: self.secret_key_env.clone(),
                password_file: self.secret_key_file.clone(),
            }
            .resolve()?
            .unwrap_or_default(),
            (None, None, None) => {
                return Err(ConfigError::Invalid(
                    "security.secret_key (or secret_key_env / secret_key_file) is required".into(),
                ));
            }
        };
        crate::secret::SecretKey::from_base64(&raw).map_err(|e| ConfigError::Invalid(e.to_string()))
    }
}

/// Outgoing mail. Without `smtp_url` mails are written to the log (development).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailConfig {
    /// `smtp://user@host:587?tls=required` (STARTTLS), `smtps://user@host:465` (TLS), or `smtp://localhost:1025` for
    /// Mailpit. Plain `smtp://` is unencrypted, so it is refused together with a password.
    /// Resend: `smtp://resend@smtp.resend.com:587?tls=required`, password = API key.
    #[serde(default)]
    pub smtp_url: Option<String>,
    #[serde(default)]
    pub smtp_password_env: Option<String>,
    #[serde(default = "default_mail_from")]
    pub from: String,
    /// Explicitly allows a public (https) instance without SMTP: mails, including reset links, only go to the
    /// log. Without this flag such an instance refuses to start.
    #[serde(default)]
    pub log_only: bool,
    /// Look of the HTML part of the mails.
    #[serde(default)]
    pub brand: MailBrand,
}

/// Header, button colour and footer of the HTML mails (every mail also has a complete plain-text part).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailBrand {
    /// Shown in the header when there is no logo, and in the footer.
    #[serde(default = "default_brand_name")]
    pub name: String,
    /// Absolute https URL of a logo for the header (for the header colour), e.g.
    /// `https://cp.example.org/media/site/logo-1.png` after uploading it under Staff → Theme.
    #[serde(default)]
    pub logo_url: Option<String>,
    /// Width of the logo in the header in pixels (60 to 560). Use a larger one for a logo with fine detail.
    #[serde(default = "default_logo_width")]
    pub logo_width: u16,
    /// `#rrggbb` of the header band.
    #[serde(default = "default_header_color")]
    pub header_color: String,
    /// `#rrggbb` of the button.
    #[serde(default = "default_accent_color")]
    pub accent_color: String,
    /// `#rrggbb` of the button text.
    #[serde(default = "default_accent_text_color")]
    pub accent_text_color: String,
    /// Links in the footer, e.g. the forum and a Discord invite.
    #[serde(default)]
    pub links: Vec<MailLink>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailLink {
    pub label: String,
    pub url: String,
    /// Small icon before the label: `discord`, `github`, `forum`, `panel` (shipped with MidgardCP) or an absolute
    /// image URL (PNG, about 48 px).
    #[serde(default)]
    pub icon: Option<String>,
}

fn default_brand_name() -> String {
    "MidgardCP".into()
}

fn default_logo_width() -> u16 {
    220
}

fn default_header_color() -> String {
    "#171008".into()
}

fn default_accent_color() -> String {
    "#F2AF48".into()
}

fn default_accent_text_color() -> String {
    "#171008".into()
}

impl Default for MailBrand {
    fn default() -> Self {
        Self {
            name: default_brand_name(),
            logo_url: None,
            logo_width: default_logo_width(),
            header_color: default_header_color(),
            accent_color: default_accent_color(),
            accent_text_color: default_accent_text_color(),
            links: Vec::new(),
        }
    }
}

/// Icons shipped under `/mail/<name>.png`.
pub const MAIL_ICONS: [&str; 4] = ["discord", "github", "forum", "panel"];

impl MailBrand {
    /// Colours must be `#rrggbb` and URLs absolute http(s): the values go into the HTML of every mail.
    pub fn check(&self) -> Result<(), String> {
        let hex = |c: &str| {
            c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit())
        };
        for (k, c) in [
            ("header_color", &self.header_color),
            ("accent_color", &self.accent_color),
            ("accent_text_color", &self.accent_text_color),
        ] {
            if !hex(c) {
                return Err(format!("mail.brand.{k} must look like #rrggbb"));
            }
        }
        let web = |u: &str| u.starts_with("https://") || u.starts_with("http://");
        if !(60..=560).contains(&self.logo_width) {
            return Err("mail.brand.logo_width must be between 60 and 560".into());
        }
        if self.logo_url.as_deref().is_some_and(|u| !web(u)) {
            return Err("mail.brand.logo_url must be an absolute http(s) URL".into());
        }
        if let Some(l) = self.links.iter().find(|l| {
            l.icon
                .as_deref()
                .is_some_and(|i| !web(i) && !MAIL_ICONS.contains(&i))
        }) {
            return Err(format!(
                "mail.brand.links: icon of {} must be one of {MAIL_ICONS:?} or an absolute http(s) URL",
                l.label
            ));
        }
        if let Some(l) = self.links.iter().find(|l| !web(&l.url)) {
            return Err(format!(
                "mail.brand.links: {} is not an absolute http(s) URL",
                l.url
            ));
        }
        Ok(())
    }
}

fn default_mail_from() -> String {
    "MidgardCP <noreply@localhost>".into()
}

impl Default for MailConfig {
    fn default() -> Self {
        Self {
            smtp_url: None,
            smtp_password_env: None,
            from: default_mail_from(),
            log_only: false,
            brand: MailBrand::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    #[serde(default = "default_bind")]
    pub bind: String,
    /// Public base URL, used in mails and OAuth redirects.
    #[serde(default)]
    pub public_url: Option<String>,
    /// Writable directory for assets, uploads and realm data checkouts (`/data` in the container).
    #[serde(default = "default_data_dir")]
    pub data_dir: PathBuf,
    /// Largest client asset ZIP staff may upload (MiB).
    #[serde(default = "default_asset_upload_mb")]
    pub asset_upload_mb: u64,
    /// Absolute https URL of the picture shown when a link to the site is shared (Discord, Telegram, social sites;
    /// 1200×630 works best). Without it the banner (Staff → Website) is used, then the logo.
    #[serde(default)]
    pub preview_image_url: Option<String>,
}

fn default_asset_upload_mb() -> u64 {
    2048
}

fn default_data_dir() -> PathBuf {
    PathBuf::from("data")
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: default_bind(),
            public_url: None,
            data_dir: default_data_dir(),
            asset_upload_mb: default_asset_upload_mb(),
            preview_image_url: None,
        }
    }
}

fn default_bind() -> String {
    "0.0.0.0:8080".into()
}

/// The panel's own PostgreSQL database.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatabaseConfig {
    /// `postgres://user@host:5432/midgard_cp`; the password may also come from `password_env`/`password_file`.
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub password_env: Option<String>,
    #[serde(default)]
    pub password_file: Option<PathBuf>,
    #[serde(default = "default_true")]
    pub migrate_on_start: bool,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            url: None,
            password_env: None,
            password_file: None,
            migrate_on_start: true,
        }
    }
}

impl DatabaseConfig {
    pub fn secret(&self) -> SecretSource {
        SecretSource {
            password_env: self.password_env.clone(),
            password_file: self.password_file.clone(),
        }
    }
}

fn default_true() -> bool {
    true
}

/// Where a password comes from, if it is not part of the URL.
#[derive(Debug, Clone, Default)]
pub struct SecretSource {
    pub password_env: Option<String>,
    pub password_file: Option<PathBuf>,
}

impl SecretSource {
    pub fn resolve(&self) -> Result<Option<String>, ConfigError> {
        if let Some(var) = &self.password_env {
            return std::env::var(var)
                .map(Some)
                .map_err(|_| ConfigError::SecretEnv(var.clone()));
        }
        if let Some(path) = &self.password_file {
            let text = std::fs::read_to_string(path).map_err(|source| ConfigError::SecretFile {
                path: path.clone(),
                source,
            })?;
            return Ok(Some(text.trim_end_matches(['\r', '\n']).to_string()));
        }
        Ok(None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GameMode {
    Renewal,
    PreRenewal,
}

/// How rAthena stores game account passwords (`use_MD5_passwords`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PasswordScheme {
    Plain,
    #[default]
    Md5,
}

/// How web rewards reach the game (docs/02 §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeliveryMode {
    /// No delivery into this realm.
    #[default]
    None,
    /// RODEX mail with receipt table and recall before expiry.
    Rodex,
    /// Courier NPC reading `midgardcp_claim` (at most once).
    Claim,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RealmConfig {
    /// Stable id used in URLs: lowercase letters, digits and `-`, 1–32 characters.
    pub id: String,
    pub name: String,
    /// Renewal or pre-renewal; detected from the data source when missing.
    #[serde(default)]
    pub mode: Option<GameMode>,
    /// PACKETVER of the server; RODEX limits depend on it. Unknown = RODEX off.
    #[serde(default)]
    pub packetver: Option<u32>,
    pub db: RealmDb,
    #[serde(default)]
    pub password_scheme: PasswordScheme,
    #[serde(default)]
    pub delivery: DeliveryMode,
    /// Accounts with `group_id` at or above this are hidden from rankings.
    #[serde(default = "default_gm_group_min")]
    pub gm_group_min: i32,
    /// Hide those accounts from "who is online" and the player count too (default). `false` counts and lists everybody who is
    /// online: for a server before launch, where the testers are administrators, or one where the staff play like everybody.
    #[serde(default = "default_true")]
    pub online_hides_gm: bool,
    #[serde(default)]
    pub data: Option<RealmData>,
    #[serde(default)]
    pub status: Option<StatusPorts>,
    /// Time zone of the game server (IANA name, e.g. `Europe/Berlin`): rAthena schedules (WoE) use its local time.
    /// Missing = UTC, the default inside a container without `TZ`.
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// A new master account gets a game account with the same name (and password) in this realm, as soon as its address
    /// is confirmed. Turn off for a realm where players create accounts themselves.
    #[serde(default = "default_true")]
    pub signup_game_account: bool,
    /// Game group (`login.group_id`) that a web role stands for, e.g. `{ admin = 99, gm = 40 }`. When the roles of a
    /// master account change, its game accounts in this realm get the highest group of its roles (and go back to 0
    /// when the last mapped role is taken away). Empty = the game group is only changed by hand.
    #[serde(default)]
    pub role_groups: std::collections::BTreeMap<String, i32>,
    /// Names for the group numbers in the staff pages (`{ id = 99, name = "Supreme Admin" }`); free text, only shown.
    #[serde(default)]
    pub groups: Vec<GroupName>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupName {
    pub id: i32,
    pub name: String,
}

fn default_gm_group_min() -> i32 {
    10
}

impl RealmConfig {
    /// The `group_id` from which an account is left out of the online count and list.
    pub fn online_gm_limit(&self) -> i32 {
        if self.online_hides_gm {
            self.gm_group_min
        } else {
            i32::MAX
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RealmDb {
    /// Read connection, e.g. `mysql://midgard_ro@db:3306/ragnarok`.
    pub url: String,
    #[serde(default)]
    pub password_env: Option<String>,
    #[serde(default)]
    pub password_file: Option<PathBuf>,
    /// Separate write user (`midgard_rw`); without it the realm is read-only.
    #[serde(default)]
    pub write_url: Option<String>,
    #[serde(default)]
    pub write_password_env: Option<String>,
    /// Log database, if it is not the main one.
    #[serde(default)]
    pub log_url: Option<String>,
}

impl RealmDb {
    pub fn secret(&self) -> SecretSource {
        SecretSource {
            password_env: self.password_env.clone(),
            password_file: self.password_file.clone(),
        }
    }

    pub fn write_secret(&self) -> SecretSource {
        SecretSource {
            password_env: self.write_password_env.clone(),
            password_file: None,
        }
    }
}

/// Where the realm's `db/` and `conf/` come from.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "kebab-case", deny_unknown_fields)]
pub enum RealmData {
    /// A mounted rAthena directory (the folder that contains `db/` and `conf/`).
    Dir { path: PathBuf },
    /// A sparse git checkout (`db/`, `conf/`, `src/config/` only), refreshed at start and every `interval_minutes`.
    Git {
        /// `https://…` (or `file://…` for tests). Public rAthena forks need no token.
        url: String,
        branch: String,
        /// Environment variable with a read-only token for private repositories.
        #[serde(default)]
        token_env: Option<String>,
        /// Where to check out; default `<server.data_dir>/realms/<realm id>`.
        #[serde(default)]
        checkout: Option<PathBuf>,
        #[serde(default = "default_sync_minutes")]
        interval_minutes: u32,
    },
}

fn default_sync_minutes() -> u32 {
    15
}

impl RealmData {
    /// Local directory to read from, if one exists already.
    pub fn local_dir(&self) -> Option<&Path> {
        match self {
            Self::Dir { path } => Some(path),
            Self::Git { checkout, .. } => checkout.as_deref(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// `host:port` of the servers for the status page (e.g. `login = "203.0.113.5:6900"`). Empty = not checked.
pub struct StatusPorts {
    pub login: Option<String>,
    pub char: Option<String>,
    pub map: Option<String>,
}

impl StatusPorts {
    /// Configured targets as `(server, host:port)`.
    pub fn targets(&self) -> Vec<(&'static str, &str)> {
        [
            ("login", &self.login),
            ("char", &self.char),
            ("map", &self.map),
        ]
        .into_iter()
        .filter_map(|(k, v)| {
            v.as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(|v| (k, v))
        })
        .collect()
    }
}

impl Config {
    /// Defaults, then `file` (if it exists), then `MIDGARD__…` environment variables.
    pub fn load(file: Option<&Path>) -> Result<Self, ConfigError> {
        let mut fig = Figment::from(Serialized::defaults(Config::default()));
        if let Some(file) = file {
            fig = fig.merge(Toml::file_exact(file));
        }
        let fig = fig.merge(Env::prefixed("MIDGARD__").split("__").lowercase(true));
        Self::from_figment(fig)
    }

    pub fn from_figment(fig: Figment) -> Result<Self, ConfigError> {
        let mut cfg: Config = fig.extract().map_err(Box::new)?;
        cfg.validate()?;
        for r in &mut cfg.realms {
            if let Some(RealmData::Git {
                checkout: checkout @ None,
                ..
            }) = &mut r.data
            {
                *checkout = Some(cfg.server.data_dir.join("realms").join(&r.id));
            }
        }
        Ok(cfg)
    }

    /// The asset bucket, if one is configured and enabled.
    pub fn asset_bucket(&self) -> Option<&S3Config> {
        self.assets.s3.as_ref().filter(|s| s.enabled)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        let mut seen = HashSet::new();
        for r in &self.realms {
            if !valid_realm_id(&r.id) {
                return Err(ConfigError::Invalid(format!(
                    "realm id {:?}: use 1-32 lowercase letters, digits or '-'",
                    r.id
                )));
            }
            if !seen.insert(r.id.as_str()) {
                return Err(ConfigError::Invalid(format!(
                    "realm id {:?} is used twice",
                    r.id
                )));
            }
            if !r.db.url.starts_with("mysql://") && !r.db.url.starts_with("mariadb://") {
                return Err(ConfigError::Invalid(format!(
                    "realm {}: db.url must start with mysql://",
                    r.id
                )));
            }
            if (!r.role_groups.is_empty() || !r.groups.is_empty()) && r.db.write_url.is_none() {
                return Err(ConfigError::Invalid(format!(
                    "realm {}: role_groups needs db.write_url",
                    r.id
                )));
            }
            if r.role_groups.values().any(|g| !(0..=9999).contains(g))
                || r.groups.iter().any(|g| !(0..=9999).contains(&g.id))
            {
                return Err(ConfigError::Invalid(format!(
                    "realm {}: group ids are numbers from 0 to 9999",
                    r.id
                )));
            }
            if r.delivery != DeliveryMode::None && r.db.write_url.is_none() {
                return Err(ConfigError::Invalid(format!(
                    "realm {}: delivery = {:?} needs db.write_url",
                    r.id, r.delivery
                )));
            }
        }
        if let Some(bad) = self
            .security
            .trusted_proxies
            .iter()
            .find(|p| crate::net::IpNet::parse(p).is_none())
        {
            return Err(ConfigError::Invalid(format!(
                "security.trusted_proxies: {bad:?} is not an address or network (e.g. 10.0.0.0/8)"
            )));
        }
        if self
            .server
            .preview_image_url
            .as_deref()
            .is_some_and(|u| !u.starts_with("https://") && !u.starts_with("http://"))
        {
            return Err(ConfigError::Invalid(
                "server.preview_image_url must be an absolute http(s) URL".into(),
            ));
        }
        if self
            .public
            .umami_script
            .as_deref()
            .is_some_and(|p| !own_script_path_ok(p))
        {
            return Err(ConfigError::Invalid(
                "public.umami_script must be a path of this site, e.g. /_u/script.js".into(),
            ));
        }
        self.mail.brand.check().map_err(ConfigError::Invalid)?;
        if let Some(s3) = self.asset_bucket() {
            s3.check()
                .map_err(|e| ConfigError::Invalid(format!("assets.s3: {e}")))?;
            let https_site = self
                .server
                .public_url
                .as_deref()
                .is_some_and(|u| u.starts_with("https://"));
            if https_site && !s3.public_url.starts_with("https://") {
                return Err(ConfigError::Invalid(
                    "assets.s3.public_url must be https:// like the site (browsers block http pictures there)".into(),
                ));
            }
        }
        if let Some(bad) = self.public.embed_origins.iter().find(|o| !origin_ok(o)) {
            return Err(ConfigError::Invalid(format!(
                "public.embed_origins: {bad:?} is not an origin like https://example.org (scheme, host, optional port)"
            )));
        }
        let p = &self.public;
        if !(1..=1000).contains(&p.ranking_top)
            || p.ranking_refresh_minutes == 0
            || !(5..=3600).contains(&p.status_interval_seconds)
        {
            return Err(ConfigError::Invalid(
                "public: ranking_top 1–1000, ranking_refresh_minutes ≥ 1, status_interval_seconds 5–3600".into(),
            ));
        }
        for var in [&p.pvp_kills_var, &p.pvp_deaths_var] {
            if var.is_empty()
                || var.len() > 32
                || !var.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err(ConfigError::Invalid(format!(
                    "public: {var:?} is not a permanent character variable name"
                )));
            }
        }
        let mut seen = std::collections::HashSet::new();
        for c in &self.sso.clients {
            let id_ok = (1..=32).contains(&c.id.len())
                && c.id.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'
                });
            if !id_ok || !seen.insert(c.id.as_str()) {
                return Err(ConfigError::Invalid(format!(
                    "sso.client: id {:?} must be unique, 1–32 characters of a-z 0-9 - _",
                    c.id
                )));
            }
            if c.secret_env.is_none() && c.secret_file.is_none() {
                return Err(ConfigError::Invalid(format!(
                    "sso.client {}: secret_env or secret_file is required",
                    c.id
                )));
            }
            let uri_ok = |u: &str| {
                !u.contains('#')
                    && !u.bytes().any(|b| b <= b' ' || b == 0x7f)
                    && (u.starts_with("https://")
                        || u.starts_with("http://localhost")
                        || u.starts_with("http://127.0.0.1"))
            };
            if c.start_url.as_deref().is_some_and(|u| !uri_ok(u)) {
                return Err(ConfigError::Invalid(format!(
                    "sso.client {}: start_url must be an https URL (http only for localhost) without fragment",
                    c.id
                )));
            }
            if c.redirect_uris.is_empty() || !c.redirect_uris.iter().all(|u| uri_ok(u)) {
                return Err(ConfigError::Invalid(format!(
                    "sso.client {}: redirect_uris must be https URLs (http only for localhost) without fragment",
                    c.id
                )));
            }
        }
        let public = self
            .server
            .public_url
            .as_deref()
            .is_some_and(|u| u.starts_with("https://"));
        if public && self.mail.smtp_url.is_none() && !self.mail.log_only {
            return Err(ConfigError::Invalid(
                "server.public_url is https but mail.smtp_url is empty: set SMTP, or mail.log_only = true \
                 if mails (including password reset links) should only go to the log"
                    .into(),
            ));
        }
        Ok(())
    }

    pub fn realm(&self, id: &str) -> Option<&RealmConfig> {
        self.realms.iter().find(|r| r.id == id)
    }
}

pub fn valid_realm_id(id: &str) -> bool {
    (1..=32).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Ids that are often only digits (Discord ids, store ids): an environment variable or a TOML number arrives as a
/// number, which would otherwise stop the start with "expected a string".
mod ids {
    use serde::{Deserialize, Deserializer};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Id {
        Text(String),
        Unsigned(u64),
        Signed(i64),
    }

    impl Id {
        fn text(self) -> String {
            match self {
                Self::Text(s) => s,
                Self::Unsigned(n) => n.to_string(),
                Self::Signed(n) => n.to_string(),
            }
        }
    }

    pub fn string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        Id::deserialize(d).map(Id::text)
    }

    pub fn opt_string<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        Option::<Id>::deserialize(d).map(|o| o.map(Id::text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_ids_from_the_environment_are_read_as_text() {
        let cfg = parse(
            "[oauth.discord]\nclient_id = 1180000000000000001\nclient_secret_env = \"X\"\nguild_id = 4242\n\
             [donations.discord]\nguild_id = 1180000000000000002\nbot_token_env = \"Y\"\n",
        )
        .unwrap();
        let oauth = cfg.oauth.discord.unwrap();
        assert_eq!(
            (oauth.client_id.as_str(), oauth.guild_id.as_deref()),
            ("1180000000000000001", Some("4242"))
        );
        assert_eq!(
            cfg.donations.discord.unwrap().guild_id,
            "1180000000000000002"
        );
        let text =
            parse("[oauth.discord]\nclient_id = \"abc\"\nclient_secret_env = \"X\"\n").unwrap();
        assert_eq!(text.oauth.discord.unwrap().guild_id, None);
    }

    fn parse(toml: &str) -> Result<Config, ConfigError> {
        Config::from_figment(
            Figment::from(Serialized::defaults(Config::default())).merge(Toml::string(toml)),
        )
    }

    #[test]
    fn sso_clients_are_validated() {
        let ok = "[[sso.client]]\nid = \"forum\"\nsecret_env = \"S\"\nredirect_uris = [\"https://board.example/auth/generic\"]\n";
        let c = parse(ok).unwrap();
        assert!(c.sso.clients[0].allows_redirect("https://board.example/auth/generic"));
        assert!(!c.sso.clients[0].allows_redirect("https://board.example/auth/generic?x=1"));
        assert!(!c.sso.clients[0].allows_redirect("https://board.example/auth/generi"));
        for bad in [
            "[[sso.client]]\nid = \"Forum\"\nsecret_env = \"S\"\nredirect_uris = [\"https://a.example/x\"]\n",
            "[[sso.client]]\nid = \"forum\"\nredirect_uris = [\"https://a.example/x\"]\n",
            "[[sso.client]]\nid = \"forum\"\nsecret_env = \"S\"\nredirect_uris = [\"http://a.example/x\"]\n",
            "[[sso.client]]\nid = \"forum\"\nsecret_env = \"S\"\nredirect_uris = []\n",
            "[[sso.client]]\nid = \"forum\"\nsecret_env = \"S\"\nredirect_uris = [\"https://a.example/x#f\"]\n",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        let start = "[[sso.client]]\nid = \"forum\"\nsecret_env = \"S\"\nredirect_uris = [\"https://b.example/x\"]\nstart_url = ";
        assert!(parse(&format!("{start}\"https://b.example/auth/generic\"\n")).is_ok());
        assert!(parse(&format!("{start}\"javascript:alert(1)\"\n")).is_err());
        let twice = format!("{ok}{ok}");
        assert!(parse(&twice).is_err());
    }

    #[test]
    fn invalid_trusted_proxy_stops_the_start() {
        assert!(parse("[security]\ntrusted_proxies = [\"traefik\"]\n").is_err());
        assert!(
            parse(
                "[public]\nembed_origins = [\"https://example.org\", \"http://localhost:3000\"]\n"
            )
            .is_ok()
        );
        for bad in [
            "*",
            "https://example.org/",
            "example.org",
            "https://Example.org",
            "https://a.org; script-src *",
        ] {
            assert!(
                parse(&format!("[public]\nembed_origins = [{bad:?}]\n")).is_err(),
                "{bad}"
            );
        }
        assert!(parse("[security]\ntrusted_proxies = [\"10.0.0.0/8\", \"172.18.0.2\"]\n").is_ok());
    }

    #[test]
    fn s3_mirror_settings_are_checked_at_start() {
        let s3 = |extra: &str| {
            parse(&format!(
                "[assets.s3]\nendpoint = \"https://acc.r2.cloudflarestorage.com\"\nregion = \"auto\"\nbucket = \"ro-assets\"\n\
                 prefix = \"midgard/cp\"\naccess_key_id = \"AK1\"\nsecret_access_key_env = \"S3_SECRET\"\n{extra}"
            ))
        };
        let cfg = s3("public_url = \"https://assets.example.org/midgard/cp\"\n").unwrap();
        let c = cfg.assets.s3.unwrap();
        assert_eq!(c.public_origin(), "https://assets.example.org");
        assert_eq!(
            parse("[assets.s3]\nbucket = \"b-1\"\naccess_key_id = \"A\"\nsecret_access_key_file = \"/run/k\"\npublic_url = \"https://pub-1.r2.dev\"\n")
                .unwrap()
                .assets
                .s3
                .unwrap()
                .public_origin(),
            "https://pub-1.r2.dev"
        );
        for bad in [
            "https://assets.example.org/",
            "https://assets.example.org/x?y",
            "https://assets.example.org/../x",
            "assets.example.org",
            "https://a.org; img-src *",
        ] {
            assert!(s3(&format!("public_url = {bad:?}\n")).is_err(), "{bad}");
        }
        for prefix in ["/x", "x/", "a//b", "a/../b"] {
            assert!(
                parse(&format!("[assets.s3]\nbucket = \"b-1\"\naccess_key_id = \"A\"\nsecret_access_key_env = \"K\"\npublic_url = \"https://c.org\"\nprefix = {prefix:?}\n")).is_err(),
                "{prefix}"
            );
        }
        let https_site =
            "[server]\npublic_url = \"https://cp.example.org\"\n[mail]\nlog_only = true\n";
        let tail =
            "[assets.s3]\nbucket = \"b-1\"\naccess_key_id = \"A\"\nsecret_access_key_env = \"K\"\n";
        assert!(
            parse(&format!(
                "{https_site}{tail}public_url = \"http://minio:9000/b-1\"\n"
            ))
            .is_err()
        );
        assert!(
            parse(&format!(
                "{https_site}{tail}public_url = \"https://cdn.example.org\"\n"
            ))
            .is_ok()
        );
        assert!(
            parse(&format!(
                "{tail}public_url = \"https://cdn.example.org\"\nbucket2 = 1\n"
            ))
            .is_err()
        );
        let off = parse("[assets.s3]\nenabled = false\nendpoint = \"\"\nbucket = \"\"\naccess_key_id = \"\"\nsecret_access_key_env = \"K\"\npublic_url = \"\"\n").unwrap();
        assert!(
            off.asset_bucket().is_none(),
            "a switched-off block is not checked"
        );
        let aws = parse(&format!(
            "{tail}public_url = \"https://cdn.example.org\"\nendpoint = \"\"\n"
        ))
        .unwrap();
        assert_eq!(
            aws.asset_bucket().unwrap().endpoint(),
            None,
            "empty endpoint: AWS"
        );
        assert!(
            parse("[assets.s3]\nbucket = \"B\"\naccess_key_id = \"A\"\nsecret_access_key_env = \"K\"\npublic_url = \"https://c.org\"\n").is_err(),
            "bucket names are lower case"
        );
    }

    #[test]
    fn public_instance_needs_smtp_or_explicit_log_only() {
        let https = "[server]\npublic_url = \"https://cp.example.org\"\n";
        assert!(parse(https).is_err());
        assert!(parse(&format!("{https}[mail]\nlog_only = true\n")).is_ok());
        assert!(parse(&format!("{https}[mail]\nsmtp_url = \"smtp://mail:587\"\n")).is_ok());
        assert!(parse("[server]\npublic_url = \"http://localhost:8080\"\n").is_ok());
    }

    #[test]
    fn mail_brand_colours_and_urls_are_checked() {
        let ok = "[mail.brand]\nname = \"BurningRO\"\nlogo_url = \"https://cp.example.org/l.png\"\naccent_color = \"#FF7A00\"\n[[mail.brand.links]]\nlabel = \"Forum\"\nurl = \"https://board.example.org\"\n";
        assert!(parse(ok).is_ok());
        assert!(parse("[mail.brand]\naccent_color = \"orange\"\n").is_err());
        assert!(parse("[mail.brand]\nheader_color = \"#12\\\"><b>\"\n").is_err());
        assert!(parse("[mail.brand]\nlogo_url = \"/media/site/logo-1.png\"\n").is_err());
        assert!(parse("[mail.brand]\nlogo_width = 20\n").is_err());
        assert!(parse("[mail.brand]\nlogo_width = 320\n").is_ok());
        assert!(
            parse(
                "[mail.brand]\n[[mail.brand.links]]\nlabel = \"x\"\nurl = \"javascript:alert(1)\"\n"
            )
            .is_err()
        );
    }

    #[test]
    fn realm_file_is_read() {
        let cfg = parse(
            r#"
            [database]
            url = "postgres://midgard@localhost/midgard_cp"
            password_env = "PG_PASS"

            [[realm]]
            id = "hr"
            name = "Example HR"
            packetver = 20180620
            delivery = "claim"
            db = { url = "mysql://midgard_ro@db/ragnarok", write_url = "mysql://midgard_rw@db/ragnarok" }
            data = { source = "dir", path = "/srv/rathena" }
            "#,
        )
        .unwrap();
        let hr = cfg.realm("hr").unwrap();
        assert_eq!(hr.delivery, DeliveryMode::Claim);
        assert_eq!(hr.password_scheme, PasswordScheme::Md5);
        assert_eq!(hr.gm_group_min, 10);
        assert_eq!(
            hr.data.as_ref().unwrap().local_dir(),
            Some(Path::new("/srv/rathena"))
        );
        assert_eq!(
            cfg.database.secret().password_env.as_deref(),
            Some("PG_PASS")
        );

        // administrators are left out of "who is online" unless the realm says otherwise
        let hide = parse("[server]\ndata_dir = \"/data\"\n[[realm]]\nid = \"hr\"\nname = \"H\"\ndb = { url = \"mysql://x@y/z\" }").unwrap();
        assert_eq!(hide.realm("hr").unwrap().online_gm_limit(), 10);
        let show = parse("[server]\ndata_dir = \"/data\"\n[[realm]]\nid = \"hr\"\nname = \"H\"\nonline_hides_gm = false\ndb = { url = \"mysql://x@y/z\" }").unwrap();
        assert_eq!(show.realm("hr").unwrap().online_gm_limit(), i32::MAX);

        let git = parse(
            "[server]\ndata_dir = \"/data\"\n[[realm]]\nid = \"mlr\"\nname = \"M\"\ndb = { url = \"mysql://x@y/z\" }\n\
             data = { source = \"git\", url = \"https://github.com/o/r\", branch = \"m-lr\", token_env = \"T\" }",
        )
        .unwrap();
        let data = git.realm("mlr").unwrap().data.as_ref().unwrap();
        assert_eq!(data.local_dir(), Some(Path::new("/data/realms/mlr")));
        assert!(matches!(
            data,
            RealmData::Git {
                interval_minutes: 15,
                ..
            }
        ));
    }

    #[test]
    fn invalid_realms_are_rejected() {
        let dup = r#"
            [[realm]]
            id = "hr"
            name = "a"
            db = { url = "mysql://x@y/z" }
            [[realm]]
            id = "hr"
            name = "b"
            db = { url = "mysql://x@y/z" }
        "#;
        assert!(matches!(parse(dup), Err(ConfigError::Invalid(m)) if m.contains("twice")));
        let bad_id = "[[realm]]\nid = \"HR!\"\nname = \"a\"\ndb = { url = \"mysql://x@y/z\" }";
        assert!(matches!(parse(bad_id), Err(ConfigError::Invalid(_))));
        let no_write = "[[realm]]\nid = \"hr\"\nname = \"a\"\ndelivery = \"rodex\"\ndb = { url = \"mysql://x@y/z\" }";
        assert!(matches!(parse(no_write), Err(ConfigError::Invalid(m)) if m.contains("write_url")));
    }

    #[test]
    fn defaults_survive_the_figment_base_layer() {
        let cfg = parse("[database]\nurl = \"postgres://x@y/z\"").unwrap();
        assert!(cfg.database.migrate_on_start);
        assert_eq!(cfg.server.bind, "0.0.0.0:8080");
        assert!(
            !parse("[database]\nmigrate_on_start = false")
                .unwrap()
                .database
                .migrate_on_start
        );
    }

    #[test]
    fn umami_script_is_a_path_of_this_site() {
        assert!(own_script_path_ok("/_u/script.js"));
        for bad in [
            "//evil.test/a.js",
            "https://evil.test/a.js",
            "a.js",
            "/a.js\"",
            "/a b.js",
            "",
        ] {
            assert!(!own_script_path_ok(bad), "{bad}");
        }
    }

    #[test]
    fn unknown_keys_are_errors() {
        assert!(parse("[server]\nbindd = \"x\"").is_err());
    }
}
