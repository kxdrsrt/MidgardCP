//! Discord roles for donors (module `donations`, `[donations.discord]`; docs/05-features.md). Staff sets tiers ("from
//! 10 €: Supporter"); every donor with a linked Discord account gets the highest tier reached, counted like the credit
//! reversal: refunds and withheld chargebacks do not count. Endpoints checked against discord-api-docs (2026-11-27):
//! `PUT`/`DELETE /guilds/{guild}/members/{user}/roles/{role}` (204; `10007` unknown member, `10011` unknown role), a bot
//! only grants roles below its own highest role. What was given is kept in `discord_donor_role`, so Discord is only
//! called when something changed.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use midgard_store::donation;
use serde::Serialize;
use serde_json::{Value, json};
use time::OffsetDateTime;
use utoipa::ToSchema;

use super::admin::{Staff, audit};
use super::features;
use super::{ApiError, ApiResult, Authed, ClientIp, Problem};
use crate::app::AppState;

const API: &str = "https://discord.com/api/v10";
const ERR: &str = "application/problem+json";
const TIMEOUT: Duration = Duration::from_secs(10);
/// A donor who was not in the server is tried again after this long (or at once with "sync now").
const RETRY_MISSING: time::Duration = time::Duration::hours(6);
const MANAGE_ROLES: u64 = 1 << 28;
const ADMINISTRATOR: u64 = 1 << 3;

fn snowflake(s: &str) -> bool {
    (1..=20).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_digit())
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Done,
    UnknownMember,
    UnknownRole,
    RateLimited,
    Failed(&'static str),
}

pub struct Bot {
    base: String,
    guild_id: String,
    token: String,
}

impl Bot {
    /// `None` when `[donations.discord]` is missing, its token cannot be read or the server id is not one.
    pub fn from(st: &AppState) -> Option<Self> {
        let c = st.api.config.donations.discord.as_ref()?;
        let token = c
            .bot_token()
            .resolve()
            .ok()
            .flatten()
            .filter(|t| !t.is_empty())?;
        snowflake(&c.guild_id).then(|| Self {
            base: c.endpoint_base.clone().unwrap_or_else(|| API.into()),
            guild_id: c.guild_id.clone(),
            token,
        })
    }

    fn request(
        &self,
        st: &AppState,
        method: reqwest::Method,
        path: &str,
    ) -> reqwest::RequestBuilder {
        st.api
            .http
            .request(method, format!("{}{path}", self.base))
            .header(
                reqwest::header::AUTHORIZATION,
                format!("Bot {}", self.token),
            )
            .timeout(TIMEOUT)
    }

    async fn get(&self, st: &AppState, path: &str) -> Result<Value, &'static str> {
        let res = self
            .request(st, reqwest::Method::GET, path)
            .send()
            .await
            .map_err(|_| "discord_unreachable")?;
        match res.status().as_u16() {
            200..=299 => res.json().await.map_err(|_| "discord_refused"),
            401 => Err("discord_unauthorized"),
            403 => Err("discord_forbidden"),
            404 => Err("discord_not_in_server"),
            429 => Err("discord_rate_limited"),
            _ => Err("discord_refused"),
        }
    }

    /// Gives (`PUT`) or takes (`DELETE`) a role.
    async fn role(
        &self,
        st: &AppState,
        method: reqwest::Method,
        user: &str,
        role: &str,
    ) -> Outcome {
        if !snowflake(user) || !snowflake(role) {
            return Outcome::Failed("discord_refused");
        }
        let path = format!("/guilds/{}/members/{user}/roles/{role}", self.guild_id);
        let Ok(res) = self
            .request(st, method, &path)
            .header("X-Audit-Log-Reason", "MidgardCP donor tier")
            .send()
            .await
        else {
            return Outcome::Failed("discord_unreachable");
        };
        match res.status().as_u16() {
            200..=299 => Outcome::Done,
            429 => Outcome::RateLimited,
            401 => Outcome::Failed("discord_unauthorized"),
            403 => Outcome::Failed("discord_forbidden"),
            404 => {
                let code = res
                    .json::<Value>()
                    .await
                    .ok()
                    .and_then(|v| v.get("code").and_then(Value::as_u64));
                match code {
                    Some(10007) => Outcome::UnknownMember,
                    Some(10011) => Outcome::UnknownRole,
                    _ => Outcome::Failed("discord_not_in_server"),
                }
            }
            _ => Outcome::Failed("discord_refused"),
        }
    }
}

#[derive(Debug, Default, Serialize, ToSchema)]
pub struct DonorSyncReport {
    /// Roles given (new or another tier).
    given: u32,
    /// Roles taken off.
    taken: u32,
    /// Donors whose Discord account is not in the server (tried again later).
    not_in_server: u32,
    failed: u32,
    /// The first problem (`discord_forbidden`, `discord_role_unknown`, `discord_rate_limited`, …).
    error: Option<String>,
}

impl DonorSyncReport {
    /// Counts a failure; `true` when the rest of the run cannot work either.
    fn fail(&mut self, code: &str) -> bool {
        self.failed += 1;
        self.error.get_or_insert_with(|| code.to_string());
        matches!(
            code,
            "discord_unauthorized" | "discord_unreachable" | "discord_rate_limited"
        )
    }
}

fn lock() -> &'static tokio::sync::Mutex<()> {
    static L: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    L.get_or_init(tokio::sync::Mutex::default)
}

/// Brings every donor's role in line with the tiers. One run at a time. `force`: give every wanted role again, also
/// unchanged ones (someone took it by hand) and to donors who were not in the server.
pub async fn sync(st: &AppState, force: bool) -> Result<DonorSyncReport, &'static str> {
    let _one = lock().lock().await;
    let bot = Bot::from(st).ok_or("discord_off")?;
    let mut report = DonorSyncReport::default();
    if !features::effective(st).await.is_ok_and(|f| f.donations) {
        return Ok(report);
    }
    let internal = |_| "internal";
    let settings = super::donations::settings(st)
        .await
        .map_err(|_| "internal")?;
    let mut tiers = settings.donor_roles;
    tiers.sort_by_key(|t| t.min_total);
    let wanted: HashMap<_, _> = donation::discord_donors(&st.pg, &settings.currency)
        .await
        .map_err(internal)?
        .into_iter()
        .filter(|(_, discord, _)| snowflake(discord))
        .filter_map(|(account, discord, total)| {
            let tier = tiers.iter().rev().find(|t| t.min_total <= total)?;
            Some((account, (discord, tier.role_id.clone())))
        })
        .collect();
    let had: HashMap<_, _> = donation::donor_roles(&st.pg)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|r| (r.account_id, r))
        .collect();
    let accounts: HashSet<_> = wanted.keys().chain(had.keys()).copied().collect();
    let now = OffsetDateTime::now_utc();
    for account in accounts {
        let want = wanted.get(&account);
        let have = had.get(&account);
        let same_person = |h: &donation::DonorRole| want.is_some_and(|(d, _)| *d == h.discord_id);
        if !force
            && let (Some((_, role)), Some(h)) = (want, have)
            && same_person(h)
            && (h.role_id.as_deref() == Some(role.as_str())
                || (h.role_id.is_none() && now - h.synced_at < RETRY_MISSING))
        {
            continue;
        }
        // The old role comes off unless it is still the wanted one for the same Discord account.
        if let Some(h) = have
            && let Some(old) = h.role_id.as_deref()
            && !(same_person(h) && want.is_some_and(|(_, r)| r == old))
        {
            match bot
                .role(st, reqwest::Method::DELETE, &h.discord_id, old)
                .await
            {
                Outcome::Done => report.taken += 1,
                // Left the server, or the role was deleted: nothing to take.
                Outcome::UnknownMember | Outcome::UnknownRole => {}
                Outcome::RateLimited => {
                    report.fail("discord_rate_limited");
                    return Ok(report);
                }
                Outcome::Failed(code) => {
                    if report.fail(code) {
                        return Ok(report);
                    }
                    continue;
                }
            }
        }
        let Some((discord, role)) = want else {
            donation::clear_donor_role(&st.pg, account)
                .await
                .map_err(internal)?;
            continue;
        };
        match bot.role(st, reqwest::Method::PUT, discord, role).await {
            Outcome::Done => {
                if have
                    .is_none_or(|h| !same_person(h) || h.role_id.as_deref() != Some(role.as_str()))
                {
                    report.given += 1;
                }
                donation::set_donor_role(&st.pg, account, discord, Some(role))
                    .await
                    .map_err(internal)?;
            }
            Outcome::UnknownMember => {
                report.not_in_server += 1;
                donation::set_donor_role(&st.pg, account, discord, None)
                    .await
                    .map_err(internal)?;
            }
            Outcome::UnknownRole => {
                report.fail("discord_role_unknown");
            }
            Outcome::RateLimited => {
                report.fail("discord_rate_limited");
                return Ok(report);
            }
            Outcome::Failed(code) => {
                if report.fail(code) {
                    return Ok(report);
                }
            }
        }
    }
    Ok(report)
}

/// Syncs in the background (after a donation, a refund, new tiers, a linked or unlinked Discord account).
pub fn nudge(st: &AppState) {
    if Bot::from(st).is_none() {
        return;
    }
    let st = st.clone();
    tokio::spawn(async move {
        match sync(&st, false).await {
            Ok(r) if r.error.is_some() => tracing::warn!(?r, "discord donor roles"),
            Ok(_) => {}
            Err(code) => tracing::warn!("discord donor roles: {code}"),
        }
    });
}

// ---------- player ----------

#[derive(Serialize, ToSchema)]
pub struct DonorStandingView {
    currency: String,
    /// Donated so far (minor units; refunds and withheld chargebacks do not count).
    total: i64,
    /// A Discord account is linked (needed for the role).
    discord_linked: bool,
}

/// What the signed-in account donated so far, for the Discord tiers on the donation page.
#[utoipa::path(get, path = "/me/donations/standing", tag = "donations", operation_id = "my_donation_standing",
    responses((status = OK, body = DonorStandingView, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Module off")))]
pub async fn standing(
    State(st): State<AppState>,
    auth: Authed,
) -> ApiResult<Json<DonorStandingView>> {
    features::need(&st, |f| f.donations).await?;
    let currency = super::donations::settings(&st).await?.currency;
    let total = donation::donated(&st.pg, auth.account.id, &currency).await?;
    let discord_linked = midgard_store::identity::list(&st.pg, auth.account.id)
        .await?
        .iter()
        .any(|i| i.provider == "discord");
    Ok(Json(DonorStandingView {
        currency,
        total,
        discord_linked,
    }))
}

// ---------- staff ----------

#[derive(Serialize, ToSchema)]
pub struct GuildRole {
    id: String,
    name: String,
    /// `0xRRGGBB`; 0 = no colour.
    color: u32,
    /// Below the bot's highest role and the bot may manage roles.
    assignable: bool,
}

#[derive(Serialize, ToSchema)]
pub struct DonorDiscordView {
    /// `[donations.discord]` is set and its token readable.
    configured: bool,
    /// The bot's name.
    bot: Option<String>,
    /// The bot has "Manage Roles" (or is administrator).
    can_manage_roles: bool,
    /// The server's roles, highest first, without `@everyone` and roles of integrations.
    roles: Vec<GuildRole>,
    /// Donors who have a role now.
    given: i64,
    /// Why the server could not be read (`discord_unauthorized`, `discord_not_in_server`, …).
    error: Option<String>,
}

fn color_of(role: &Value) -> u32 {
    role.pointer("/colors/primary_color")
        .or_else(|| role.get("color"))
        .and_then(Value::as_u64)
        .and_then(|c| u32::try_from(c).ok())
        .unwrap_or(0)
}

async fn read_server(
    st: &AppState,
    bot: &Bot,
) -> Result<(String, bool, Vec<GuildRole>), &'static str> {
    let me = bot.get(st, "/users/@me").await?;
    let me_id = me
        .get("id")
        .and_then(Value::as_str)
        .ok_or("discord_refused")?;
    let name = me
        .get("username")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let member = bot
        .get(st, &format!("/guilds/{}/members/{me_id}", bot.guild_id))
        .await?;
    let roles = bot
        .get(st, &format!("/guilds/{}/roles", bot.guild_id))
        .await?;
    let roles = roles.as_array().cloned().unwrap_or_default();
    let mine: HashSet<&str> = member
        .get("roles")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .chain(std::iter::once(bot.guild_id.as_str()))
        .collect();
    let id = |r: &Value| {
        r.get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let position = |r: &Value| r.get("position").and_then(Value::as_i64).unwrap_or(0);
    let own: Vec<&Value> = roles
        .iter()
        .filter(|r| mine.contains(id(r).as_str()))
        .collect();
    let top = own.iter().map(|r| position(r)).max().unwrap_or(0);
    let perms = own
        .iter()
        .filter_map(|r| r.get("permissions").and_then(Value::as_str))
        .filter_map(|p| p.parse::<u64>().ok())
        .fold(0, |a, p| a | p);
    let can = perms & (MANAGE_ROLES | ADMINISTRATOR) != 0;
    let mut list: Vec<(i64, GuildRole)> = roles
        .iter()
        .filter(|r| {
            id(r) != bot.guild_id && !r.get("managed").and_then(Value::as_bool).unwrap_or(false)
        })
        .map(|r| {
            (
                position(r),
                GuildRole {
                    id: id(r),
                    name: r
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    color: color_of(r),
                    assignable: can && position(r) < top,
                },
            )
        })
        .collect();
    list.sort_by_key(|a| std::cmp::Reverse(a.0));
    Ok((name, can, list.into_iter().map(|(_, r)| r).collect()))
}

/// The Discord server as the bot sees it: its roles (for picking tiers) and whether it may give them (permission
/// `donations.manage`).
#[utoipa::path(get, path = "/admin/donations/discord", tag = "admin", operation_id = "admin_donations_discord",
    responses((status = OK, body = DonorDiscordView, description = "Success (also when Discord could not be read; see `error`)"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`donations.manage`)")))]
pub async fn admin_discord(
    State(st): State<AppState>,
    s: Staff,
) -> ApiResult<Json<DonorDiscordView>> {
    s.need("donations.manage")?;
    let given = donation::donor_roles(&st.pg)
        .await?
        .iter()
        .filter(|r| r.role_id.is_some())
        .count() as i64;
    let mut view = DonorDiscordView {
        configured: false,
        bot: None,
        can_manage_roles: false,
        roles: Vec::new(),
        given,
        error: None,
    };
    let Some(bot) = Bot::from(&st) else {
        return Ok(Json(view));
    };
    view.configured = true;
    match read_server(&st, &bot).await {
        Ok((name, can, roles)) => {
            view.bot = Some(name);
            view.can_manage_roles = can;
            view.roles = roles;
        }
        Err(code) => view.error = Some(code.into()),
    }
    Ok(Json(view))
}

/// Syncs now and gives every wanted role again (permission `donations.manage`).
#[utoipa::path(post, path = "/admin/donations/discord/sync", tag = "admin", operation_id = "admin_donations_discord_sync",
    responses((status = OK, body = DonorSyncReport, description = "Done (problems in `error`)"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`donations.manage`)"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`discord_off` (no `[donations.discord]`)")))]
pub async fn admin_sync(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
) -> ApiResult<Json<DonorSyncReport>> {
    s.need("donations.manage")?;
    let report = sync(&st, true).await.map_err(|code| match code {
        "discord_off" => ApiError::conflict("discord_off"),
        _ => ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, code),
    })?;
    audit(
        &st,
        &s,
        "donations.discord_synced",
        "donations",
        None,
        ip,
        json!(report),
    )
    .await?;
    Ok(Json(report))
}
